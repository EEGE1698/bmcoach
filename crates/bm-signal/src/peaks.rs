//! 峰值偵測（NaN＝沒有資料，不會成為峰值）。

/// 高度至少 `min_height`、彼此相距至少 `min_distance` 的局部極大；高的優先。回傳依索引排序。
pub fn find_peaks(xs: &[f64], min_height: f64, min_distance: usize) -> Vec<usize> {
    let n = xs.len();
    let mut cands: Vec<usize> = (0..n)
        .filter(|&i| {
            let v = xs[i];
            if !v.is_finite() || v < min_height {
                return false;
            }
            let l = if i > 0 { xs[i - 1] } else { f64::NEG_INFINITY };
            let r = if i + 1 < n { xs[i + 1] } else { f64::NEG_INFINITY };
            (v >= l || !l.is_finite()) && (v > r || !r.is_finite())
        })
        .collect();
    cands.sort_by(|a, b| xs[*b].partial_cmp(&xs[*a]).unwrap_or(std::cmp::Ordering::Equal));
    let mut chosen: Vec<usize> = Vec::new();
    for c in cands {
        if chosen.iter().all(|k| k.abs_diff(c) >= min_distance) {
            chosen.push(c);
        }
    }
    chosen.sort_unstable();
    chosen
}

#[cfg(test)]
mod tests {
    #[test]
    fn peaks_respect_distance_and_nan() {
        let x = [0.0, 1.0, 0.0, 5.0, 4.9, 0.0, f64::NAN, 3.0, 0.0];
        assert_eq!(super::find_peaks(&x, 0.5, 2), vec![1, 3, 7]);
        assert_eq!(super::find_peaks(&x, 0.5, 4), vec![3, 7]);
    }
}
