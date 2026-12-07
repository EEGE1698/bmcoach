//! 動態時間校正（DTW）：把快慢不同的兩段動作對齊（§11.5 雙骨架、§9 範本比對）。
//!
//! 每幀是一個多維向量（例如多個關節角度）。只比兩邊都看得到的維度；一個都沒有時加固定懲罰。

use bm_core::obs::Obs;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DtwParams {
    /// Sakoe-Chiba 帶寬（以較長序列的比例；1.0 = 不限制）
    pub band_frac: f64,
    /// 兩幀沒有共同看得到的維度時的距離
    pub unseen_penalty: f64,
    /// 允許 b 的開頭與結尾不對齊（在較長的 b 裡找 a）
    pub open_ends: bool,
}

impl Default for DtwParams {
    fn default() -> Self {
        DtwParams { band_frac: 0.3, unseen_penalty: 1.0, open_ends: false }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DtwResult {
    pub cost: f64,
    pub normalized_cost: f64,
    pub path: Vec<(usize, usize)>,
    /// 路徑上兩邊都沒有共同可見維度的步數
    pub unseen_steps: usize,
}

fn local(a: &[Obs<f64>], b: &[Obs<f64>], penalty: f64) -> (f64, bool) {
    let mut s = 0.0;
    let mut n = 0;
    for (x, y) in a.iter().zip(b) {
        if let (Obs::Seen(x), Obs::Seen(y)) = (x, y) {
            s += (x - y).abs();
            n += 1;
        }
    }
    if n == 0 {
        (penalty, true)
    } else {
        (s / n as f64, false)
    }
}

pub fn dtw(a: &[Vec<Obs<f64>>], b: &[Vec<Obs<f64>>], p: &DtwParams) -> Option<DtwResult> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        return None;
    }
    let band = if p.open_ends { m } else { ((p.band_frac * n.max(m) as f64).ceil() as usize).max(n.abs_diff(m) + 1) };
    let inf = f64::INFINITY;
    let mut d = vec![inf; (n + 1) * (m + 1)];
    let idx = |i: usize, j: usize| i * (m + 1) + j;
    d[idx(0, 0)] = 0.0;
    if p.open_ends {
        for j in 0..=m {
            d[idx(0, j)] = 0.0;
        }
    }
    for i in 1..=n {
        let center = (i as f64 * m as f64 / n as f64) as isize;
        let (jlo, jhi) = if p.open_ends {
            (1, m)
        } else {
            ((center - band as isize).max(1) as usize, ((center + band as isize) as usize).min(m))
        };
        for j in jlo..=jhi {
            let (c, _) = local(&a[i - 1], &b[j - 1], p.unseen_penalty);
            let best = d[idx(i - 1, j - 1)].min(d[idx(i - 1, j)]).min(d[idx(i, j - 1)]);
            if best.is_finite() {
                d[idx(i, j)] = c + best;
            }
        }
    }
    let jend = if p.open_ends {
        (1..=m).min_by(|x, y| d[idx(n, *x)].partial_cmp(&d[idx(n, *y)]).unwrap_or(std::cmp::Ordering::Equal))?
    } else {
        m
    };
    let cost = d[idx(n, jend)];
    if !cost.is_finite() {
        return None;
    }
    let (mut i, mut j) = (n, jend);
    let mut path = vec![(i - 1, j - 1)];
    let mut unseen_steps = 0;
    while i > 1 || (j > 1 && !p.open_ends) {
        if i == 1 && p.open_ends {
            break;
        }
        let cands = [(i - 1, j - 1), (i - 1, j), (i, j.saturating_sub(1))];
        let (ni, nj) = cands
            .iter()
            .filter(|(x, y)| *x >= 1 && *y >= 1)
            .min_by(|x, y| d[idx(x.0, x.1)].partial_cmp(&d[idx(y.0, y.1)]).unwrap_or(std::cmp::Ordering::Equal))
            .copied()
            .unwrap_or((1, 1));
        i = ni;
        j = nj;
        path.push((i - 1, j - 1));
        if local(&a[i - 1], &b[j - 1], p.unseen_penalty).1 {
            unseen_steps += 1;
        }
    }
    path.reverse();
    Some(DtwResult { cost, normalized_cost: cost / path.len() as f64, path, unseen_steps })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::obs::Unseen;

    fn seq(v: &[f64]) -> Vec<Vec<Obs<f64>>> {
        v.iter().map(|x| vec![Obs::Seen(*x)]).collect()
    }

    #[test]
    fn warped_copy_aligns_with_zero_cost() {
        let a = seq(&[0.0, 1.0, 2.0, 3.0, 2.0, 1.0, 0.0]);
        let b = seq(&[0.0, 0.0, 1.0, 1.0, 2.0, 3.0, 3.0, 2.0, 1.0, 0.0]);
        let r = dtw(&a, &b, &DtwParams { band_frac: 1.0, ..Default::default() }).unwrap();
        assert!(r.cost < 1e-12);
        assert_eq!(r.path.first(), Some(&(0, 0)));
        assert_eq!(r.path.last(), Some(&(6, 9)));
    }

    #[test]
    fn open_ends_finds_subsequence() {
        let a = seq(&[5.0, 6.0, 7.0]);
        let b = seq(&[0.0, 0.0, 5.0, 6.0, 7.0, 0.0]);
        let r = dtw(&a, &b, &DtwParams { open_ends: true, ..Default::default() }).unwrap();
        assert!(r.cost < 1e-12);
        assert_eq!(r.path.first().unwrap().1, 2);
    }

    #[test]
    fn unseen_frames_get_penalty_not_value() {
        let a = vec![vec![Obs::Seen(1.0)], vec![Obs::Unseen(Unseen::Occluded)]];
        let b = seq(&[1.0, 100.0]);
        let r = dtw(&a, &b, &DtwParams { band_frac: 1.0, unseen_penalty: 0.5, open_ends: false }).unwrap();
        assert!((r.cost - 0.5).abs() < 1e-12, "cost={}", r.cost);
    }
}
