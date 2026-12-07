//! 零相位低通濾波（前後各濾一次，不會讓動作時間偏移）。
//!
//! [`filtfilt_obs`] 只在連續看得到的區段內濾波，「看不到」的位置原樣保留（§10.8）。

use bm_core::obs::{Obs, Unseen};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Biquad {
    pub b: [f64; 3],
    pub a: [f64; 3],
}

/// 二階 Butterworth 低通。
pub fn butter2_lowpass(cutoff_hz: f64, fs: f64) -> Biquad {
    let fc = cutoff_hz.min(0.45 * fs);
    let w0 = 2.0 * std::f64::consts::PI * fc / fs;
    let q = std::f64::consts::FRAC_1_SQRT_2;
    let alpha = w0.sin() / (2.0 * q);
    let cw = w0.cos();
    let a0 = 1.0 + alpha;
    Biquad {
        b: [(1.0 - cw) / 2.0 / a0, (1.0 - cw) / a0, (1.0 - cw) / 2.0 / a0],
        a: [1.0, -2.0 * cw / a0, (1.0 - alpha) / a0],
    }
}

fn run(f: &Biquad, x: &[f64]) -> Vec<f64> {
    let mut y = vec![0.0; x.len()];
    let (mut x1, mut x2, mut y1, mut y2) = (x[0], x[0], x[0], x[0]); // 以首值初始化，避免起頭暫態
    for i in 0..x.len() {
        let v = f.b[0] * x[i] + f.b[1] * x1 + f.b[2] * x2 - f.a[1] * y1 - f.a[2] * y2;
        x2 = x1;
        x1 = x[i];
        y2 = y1;
        y1 = v;
        y[i] = v;
    }
    y
}

/// 前後各濾一次；兩端以奇對稱延伸減少邊緣誤差。
pub fn filtfilt(f: &Biquad, x: &[f64]) -> Vec<f64> {
    let n = x.len();
    if n < 3 {
        return x.to_vec();
    }
    let pad = (3 * 3).min(n - 1);
    let mut ext = Vec::with_capacity(n + 2 * pad);
    for i in (1..=pad).rev() {
        ext.push(2.0 * x[0] - x[i]);
    }
    ext.extend_from_slice(x);
    for i in 1..=pad {
        ext.push(2.0 * x[n - 1] - x[n - 1 - i]);
    }
    let fwd = run(f, &ext);
    let mut rev: Vec<f64> = fwd.into_iter().rev().collect();
    rev = run(f, &rev);
    rev.reverse();
    rev[pad..pad + n].to_vec()
}

/// 只在連續看得到、長度至少 `min_run` 的區段濾波；更短的區段與「看不到」原樣保留。
pub fn filtfilt_obs(xs: &[Obs<f64>], cutoff_hz: f64, fs: f64, min_run: usize) -> Vec<Obs<f64>> {
    let f = butter2_lowpass(cutoff_hz, fs);
    let mut out = xs.to_vec();
    let mut i = 0;
    while i < xs.len() {
        if !xs[i].is_seen() {
            i += 1;
            continue;
        }
        let start = i;
        while i < xs.len() && xs[i].is_seen() {
            i += 1;
        }
        if i - start >= min_run.max(3) {
            let seg: Vec<f64> = xs[start..i].iter().map(|o| o.get().unwrap_or(0.0)).collect();
            for (k, v) in filtfilt(&f, &seg).into_iter().enumerate() {
                out[start + k] = Obs::Seen(v);
            }
        }
    }
    out
}

/// 依實際時間戳濾波（可變幀率的手機影片：幀與幀的間隔不固定，用標示的 fps 濾波，截止頻率會跑掉）。
///
/// 間隔大致固定（±10%）時，用量到的幀率直接濾；不固定時先依時間線性內插到固定間隔、濾完再插回原本的時間。
/// 中間斷掉超過 2.5 個間隔的地方不內插（維持「看不到」）。
pub fn filtfilt_obs_t(times_us: &[i64], xs: &[Obs<f64>], cutoff_hz: f64, min_run: usize) -> Vec<Obs<f64>> {
    let n = xs.len().min(times_us.len());
    if n < 3 {
        return xs.to_vec();
    }
    let mut dts: Vec<i64> = times_us[..n].windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0).collect();
    if dts.is_empty() {
        return xs.to_vec();
    }
    dts.sort_unstable();
    let med = dts[dts.len() / 2] as f64;
    let uniform = times_us[..n].windows(2).all(|w| ((w[1] - w[0]) as f64 - med).abs() <= 0.1 * med);
    if uniform {
        return filtfilt_obs(&xs[..n], cutoff_hz, 1e6 / med, min_run);
    }
    // 內插到固定間隔：間隔用平均（中位數可能是忽快忽慢裡「快」的那種，會把正常的慢幀當成斷掉）
    let (t0, t1) = (times_us[0], times_us[n - 1]);
    let step = ((t1 - t0) as f64 / (n - 1) as f64).max(1.0);
    let p90 = dts[(dts.len() * 9 / 10).min(dts.len() - 1)] as f64;
    let max_gap = (2.5 * step).max(1.5 * p90);
    let fs = 1e6 / step;
    let m = (((t1 - t0) as f64 / step).floor() as usize + 1).max(2);
    let grid_t: Vec<f64> = (0..m).map(|k| t0 as f64 + k as f64 * step).collect();
    let interp = |t: f64, src_t: &[f64], src: &[Obs<f64>], max_gap: f64| -> Obs<f64> {
        let i = src_t.partition_point(|&x| x <= t);
        if i == 0 {
            return if (src_t[0] - t).abs() < 1e-6 { src[0] } else { Obs::Unseen(Unseen::NoData) };
        }
        if i >= src_t.len() {
            let last = src_t.len() - 1;
            return if (src_t[last] - t).abs() < 1e-6 { src[last] } else { Obs::Unseen(Unseen::NoData) };
        }
        let (ta, tb) = (src_t[i - 1], src_t[i]);
        match (src[i - 1].get(), src[i].get()) {
            (Some(a), Some(b)) if tb - ta <= max_gap => {
                let u = if tb > ta { (t - ta) / (tb - ta) } else { 0.0 };
                Obs::Seen(a + (b - a) * u)
            }
            _ => Obs::Unseen(Unseen::NoData),
        }
    };
    let src_t: Vec<f64> = times_us[..n].iter().map(|&t| t as f64).collect();
    let grid: Vec<Obs<f64>> = grid_t.iter().map(|&t| interp(t, &src_t, &xs[..n], max_gap)).collect();
    let filt = filtfilt_obs(&grid, cutoff_hz, fs, min_run);
    (0..n)
        .map(|k| match xs[k] {
            Obs::Seen(_) => match interp(src_t[k], &grid_t, &filt, 1.01 * step) {
                Obs::Seen(v) => Obs::Seen(v),
                _ => xs[k],
            },
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::obs::Unseen;

    #[test]
    fn variable_frame_rate_matches_uniform() {
        // 同一個訊號：一份固定 60 fps、一份間隔忽快忽慢（手機可變幀率）；濾完在相同時間點的值要接近
        // 動作（1.5 Hz）＋抖動（9 Hz，低於慢幀 30 fps 的奈奎斯特頻率，不會混疊）
        let sig = |t: f64| (2.0 * std::f64::consts::PI * 1.5 * t).sin() + 0.3 * (2.0 * std::f64::consts::PI * 9.0 * t).sin();
        let tu: Vec<i64> = (0..240).map(|i| (i as f64 * 1e6 / 60.0).round() as i64).collect();
        let mut tv: Vec<i64> = Vec::new();
        let mut t = 0.0f64;
        let mut k = 0;
        while t < 4.0 {
            tv.push((t * 1e6).round() as i64);
            t += if k % 3 == 0 { 1.0 / 30.0 } else { 1.0 / 90.0 };
            k += 1;
        }
        let xu: Vec<Obs<f64>> = tu.iter().map(|&t| Obs::Seen(sig(t as f64 / 1e6))).collect();
        let xv: Vec<Obs<f64>> = tv.iter().map(|&t| Obs::Seen(sig(t as f64 / 1e6))).collect();
        let fu = filtfilt_obs_t(&tu, &xu, 4.0, 5);
        let fv = filtfilt_obs_t(&tv, &xv, 4.0, 5);
        // 在 1–3 秒間比較（避開邊界），把均勻版內插到可變版的時間點
        let mut worst = 0.0f64;
        for (k, &t) in tv.iter().enumerate() {
            let ts = t as f64 / 1e6;
            if !(1.0..3.0).contains(&ts) {
                continue;
            }
            let i = tu.partition_point(|&x| x <= t).max(1);
            let (a, b) = (fu[i - 1].get().unwrap(), fu[i].get().unwrap());
            let u = (t - tu[i - 1]) as f64 / (tu[i] - tu[i - 1]) as f64;
            worst = worst.max((fv[k].get().unwrap() - (a + (b - a) * u)).abs());
        }
        assert!(worst < 0.06, "可變幀率濾波結果差 {worst}");
        // 抖動（9 Hz）應該被濾掉：殘差遠小於 0.3
        let resid: f64 = tv
            .iter()
            .enumerate()
            .filter(|(_, &t)| (1.0..3.0).contains(&(t as f64 / 1e6)))
            .map(|(k, &t)| (fv[k].get().unwrap() - (2.0 * std::f64::consts::PI * 1.5 * t as f64 / 1e6).sin()).abs())
            .fold(0.0, f64::max);
        assert!(resid < 0.12, "高頻沒濾乾淨：{resid}");
    }

    #[test]
    fn constant_stays_constant() {
        let x = vec![3.0; 50];
        let y = filtfilt(&butter2_lowpass(5.0, 60.0), &x);
        assert!(y.iter().all(|v| (v - 3.0).abs() < 1e-9));
    }

    #[test]
    fn unseen_is_preserved() {
        let mut xs: Vec<Obs<f64>> = (0..40).map(|i| Obs::Seen(i as f64)).collect();
        xs[10] = Obs::Unseen(Unseen::Occluded);
        xs[11] = Obs::Unseen(Unseen::Occluded);
        let ys = filtfilt_obs(&xs, 6.0, 60.0, 5);
        assert_eq!(ys[10], Obs::Unseen(Unseen::Occluded));
        assert_eq!(ys[11], Obs::Unseen(Unseen::Occluded));
        assert!(ys[20].is_seen());
    }

    #[test]
    fn zero_phase_keeps_peak_time() {
        let fs = 60.0;
        let x: Vec<f64> = (0..121).map(|i| (-(((i as f64) - 60.0) / 8.0).powi(2)).exp()).collect();
        let y = filtfilt(&butter2_lowpass(6.0, fs), &x);
        let imax = y.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap().0;
        assert_eq!(imax, 60);
    }
}
