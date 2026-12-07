//! 不靠外部函式庫的小型向量運算（核心要輕）。重的線性代數在 bm-geom。

pub type V2 = [f64; 2];
pub type V3 = [f64; 3];
/// 3×3 矩陣，列優先：`m[row][col]`。
pub type M3 = [[f64; 3]; 3];

pub fn sub2(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
pub fn add2(a: V2, b: V2) -> V2 {
    [a[0] + b[0], a[1] + b[1]]
}
pub fn scale2(a: V2, s: f64) -> V2 {
    [a[0] * s, a[1] * s]
}
pub fn dot2(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub fn norm2(a: V2) -> f64 {
    dot2(a, a).sqrt()
}
pub fn dist2(a: V2, b: V2) -> f64 {
    norm2(sub2(a, b))
}
pub fn mid2(a: V2, b: V2) -> V2 {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

pub fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn scale3(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
pub fn dot3(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
pub fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn norm3(a: V3) -> f64 {
    dot3(a, a).sqrt()
}
pub fn normalize3(a: V3) -> Option<V3> {
    let n = norm3(a);
    if n > 1e-12 {
        Some(scale3(a, 1.0 / n))
    } else {
        None
    }
}

/// 兩向量夾角（弧度）。
pub fn angle_between3(a: V3, b: V3) -> Option<f64> {
    let (na, nb) = (norm3(a), norm3(b));
    if na < 1e-12 || nb < 1e-12 {
        return None;
    }
    Some((dot3(a, b) / (na * nb)).clamp(-1.0, 1.0).acos())
}

/// 角 ABC（頂點在 B），單位度。
pub fn angle_at2(a: V2, b: V2, c: V2) -> Option<f64> {
    angle_between3([a[0] - b[0], a[1] - b[1], 0.0], [c[0] - b[0], c[1] - b[1], 0.0]).map(f64::to_degrees)
}

/// 角 ABC（頂點在 B），單位度。
pub fn angle_at3(a: V3, b: V3, c: V3) -> Option<f64> {
    angle_between3(sub3(a, b), sub3(c, b)).map(f64::to_degrees)
}

pub fn mat3_vec(m: &M3, v: V3) -> V3 {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

pub fn mat3_mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

pub fn mat3_det(m: &M3) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

pub fn mat3_inv(m: &M3) -> Option<M3> {
    let d = mat3_det(m);
    if d.abs() < 1e-15 {
        return None;
    }
    let inv_d = 1.0 / d;
    let c = |r0: usize, c0: usize, r1: usize, c1: usize| m[r0][c0] * m[r1][c1] - m[r0][c1] * m[r1][c0];
    Some([
        [c(1, 1, 2, 2) * inv_d, -c(0, 1, 2, 2) * inv_d, c(0, 1, 1, 2) * inv_d],
        [-c(1, 0, 2, 2) * inv_d, c(0, 0, 2, 2) * inv_d, -c(0, 0, 1, 2) * inv_d],
        [c(1, 0, 2, 1) * inv_d, -c(0, 0, 2, 1) * inv_d, c(0, 0, 1, 1) * inv_d],
    ])
}

pub fn mat3_transpose(m: &M3) -> M3 {
    [[m[0][0], m[1][0], m[2][0]], [m[0][1], m[1][1], m[2][1]], [m[0][2], m[1][2], m[2][2]]]
}

/// 套用單應矩陣；點落在無窮遠時回傳 `None`。
pub fn apply_h(h: &M3, p: V2) -> Option<V2> {
    let v = mat3_vec(h, [p[0], p[1], 1.0]);
    if v[2].abs() < 1e-12 {
        None
    } else {
        Some([v[0] / v[2], v[1] / v[2]])
    }
}

/// 排序（會重排輸入）後只留有限值：NaN、無限大不算（以前遇到 NaN，排序可能直接 panic）。
fn sorted_finite(xs: &mut [f64]) -> &[f64] {
    xs.sort_by(f64::total_cmp);
    let lo = xs.iter().position(|x| x.is_finite()).unwrap_or(xs.len());
    let hi = xs.iter().rposition(|x| x.is_finite()).map_or(lo, |i| i + 1);
    &xs[lo..hi.max(lo)]
}

/// 中位數（會重排輸入；只看有限值）；沒有有限值時回傳 `None`。
pub fn median(xs: &mut [f64]) -> Option<f64> {
    let v = sorted_finite(xs);
    let n = v.len();
    if n == 0 {
        return None;
    }
    Some(if n % 2 == 1 { v[n / 2] } else { 0.5 * (v[n / 2 - 1] + v[n / 2]) })
}

/// 中位數絕對偏差。
pub fn mad(xs: &[f64], med: f64) -> f64 {
    let mut d: Vec<f64> = xs.iter().map(|x| (x - med).abs()).collect();
    median(&mut d).unwrap_or(0.0)
}

/// 百分位數（0–1），線性內插；只看有限值，沒有有限值時回傳 `None`。
pub fn percentile(xs: &mut [f64], q: f64) -> Option<f64> {
    let v = sorted_finite(xs);
    if v.is_empty() {
        return None;
    }
    let pos = q.clamp(0.0, 1.0) * (v.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let w = pos - lo as f64;
    Some(v[lo] * (1.0 - w) + v[hi] * w)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NaN 混在裡面不能 panic，也不能讓結果變 NaN。
    #[test]
    fn median_and_percentile_ignore_nan() {
        let mut v = vec![1.0, f64::NAN, 3.0, -f64::NAN, 2.0, f64::INFINITY];
        assert_eq!(median(&mut v), Some(2.0));
        let mut v = vec![f64::NAN, 4.0, f64::NAN, 0.0];
        assert_eq!(percentile(&mut v, 0.5), Some(2.0));
        assert_eq!(median(&mut [f64::NAN, f64::NAN]), None);
        assert_eq!(median(&mut []), None);
        // 隨機混 NaN 的大陣列（以前有一半的機率 panic）
        let mut x: Vec<f64> = (0..500).map(|i| if i % 7 == 0 { f64::NAN } else { ((i * 37) % 101) as f64 }).collect();
        assert!(median(&mut x).is_some_and(f64::is_finite));
    }

    #[test]
    fn inverse_roundtrip() {
        let m: M3 = [[2.0, 0.5, 1.0], [0.0, 1.5, -1.0], [0.3, 0.0, 1.0]];
        let inv = mat3_inv(&m).unwrap();
        let id = mat3_mul(&m, &inv);
        for (i, row) in id.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                assert!((v - if i == j { 1.0 } else { 0.0 }).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn knee_angle() {
        let a = angle_at2([0.0, 0.0], [0.0, 1.0], [1.0, 1.0]).unwrap();
        assert!((a - 90.0).abs() < 1e-9);
    }

    #[test]
    fn median_and_percentile() {
        let mut v = vec![3.0, 1.0, 2.0, 10.0];
        assert_eq!(median(&mut v.clone()), Some(2.5));
        assert_eq!(percentile(&mut v, 1.0), Some(10.0));
    }
}
