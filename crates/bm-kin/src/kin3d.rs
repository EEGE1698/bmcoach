//! 3D 運動學小工具：角度、轉角、導數、平滑、峰值。

use bm_core::math::V3;
use bm_core::time::TimeUs;

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// b 點的夾角（度）：a-b-c。
pub fn angle_at(a: V3, b: V3, c: V3) -> Option<f64> {
    let (u, v) = (sub(a, b), sub(c, b));
    let d = norm(u) * norm(v);
    (d > 1e-9).then(|| (dot(u, v) / d).clamp(-1.0, 1.0).acos().to_degrees())
}

/// 水平面上 a→b 的方向角（弧度）。
pub fn yaw(a: V3, b: V3) -> f64 {
    (b[1] - a[1]).atan2(b[0] - a[0])
}

/// 角度去跳躍（弧度）。
pub fn unwrap(xs: &mut [Option<f64>]) {
    let mut prev: Option<f64> = None;
    let mut off = 0.0;
    for x in xs.iter_mut() {
        if let Some(v) = x {
            let mut w = *v + off;
            if let Some(p) = prev {
                while w - p > std::f64::consts::PI {
                    w -= 2.0 * std::f64::consts::PI;
                    off -= 2.0 * std::f64::consts::PI;
                }
                while w - p < -std::f64::consts::PI {
                    w += 2.0 * std::f64::consts::PI;
                    off += 2.0 * std::f64::consts::PI;
                }
            }
            *x = Some(w);
            prev = Some(w);
        }
    }
}

/// 中央差分（每秒）。
pub fn deriv(xs: &[Option<f64>], t: &[TimeUs]) -> Vec<Option<f64>> {
    let n = xs.len();
    (0..n)
        .map(|i| {
            if i == 0 || i + 1 >= n {
                return None;
            }
            let dt = (t[i + 1] - t[i - 1]) as f64 / 1e6;
            match (xs[i - 1], xs[i + 1]) {
                (Some(a), Some(b)) if dt > 0.0 => Some((b - a) / dt),
                _ => None,
            }
        })
        .collect()
}

/// 3D 點的速度大小（每秒）。
pub fn speed(ps: &[Option<V3>], t: &[TimeUs]) -> Vec<Option<f64>> {
    let n = ps.len();
    (0..n)
        .map(|i| {
            if i == 0 || i + 1 >= n {
                return None;
            }
            let dt = (t[i + 1] - t[i - 1]) as f64 / 1e6;
            match (ps[i - 1], ps[i + 1]) {
                (Some(a), Some(b)) if dt > 0.0 => Some(norm(sub(b, a)) / dt),
                _ => None,
            }
        })
        .collect()
}

/// 向量方向的角速度（弧度／秒）。
pub fn angular_speed(vs: &[Option<V3>], t: &[TimeUs]) -> Vec<Option<f64>> {
    let n = vs.len();
    (0..n)
        .map(|i| {
            if i == 0 || i + 1 >= n {
                return None;
            }
            let dt = (t[i + 1] - t[i - 1]) as f64 / 1e6;
            match (vs[i - 1], vs[i + 1]) {
                (Some(a), Some(b)) if dt > 0.0 => {
                    let d = norm(a) * norm(b);
                    (d > 1e-9).then(|| (dot(a, b) / d).clamp(-1.0, 1.0).acos() / dt)
                }
                _ => None,
            }
        })
        .collect()
}

/// 移動平均（視窗 2k+1，看不到的點跳過）。
pub fn smooth(xs: &[Option<f64>], k: usize) -> Vec<Option<f64>> {
    let n = xs.len();
    (0..n)
        .map(|i| {
            xs[i]?;
            let (a, b) = (i.saturating_sub(k), (i + k + 1).min(n));
            let v: Vec<f64> = xs[a..b].iter().flatten().copied().collect();
            (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
        })
        .collect()
}

/// 範圍內絕對值最大的點：(時間, 值)。
pub fn peak(xs: &[Option<f64>], t: &[TimeUs], range: std::ops::Range<usize>) -> Option<(TimeUs, f64)> {
    range
        .filter_map(|i| xs.get(i).copied().flatten().map(|v| (t[i], v)))
        .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap_or(std::cmp::Ordering::Equal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert!((angle_at([1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]).unwrap() - 90.0).abs() < 1e-9);
        let mut a = vec![Some(3.1), Some(-3.1), Some(-3.0)];
        unwrap(&mut a);
        assert!(a[1].unwrap() > 3.0 && a[2].unwrap() > 3.2);
        let t: Vec<i64> = (0..5).map(|i| i * 10_000).collect();
        let d = deriv(&[Some(0.0), Some(1.0), Some(2.0), Some(3.0), Some(4.0)], &t);
        assert!((d[2].unwrap() - 100.0).abs() < 1e-9);
    }
}
