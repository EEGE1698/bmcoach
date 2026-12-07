//! 揮拍速度與峰值（擊球事件的候選）。

use crate::view::View;
use bm_core::math::{dist2, mad, median, percentile};
use bm_core::obs::{Obs, Unseen};
use bm_core::skeleton::Joint;
use bm_core::time::TimeUs;
use bm_signal::peaks::find_peaks;

/// 每幀兩手腕中較快的速度（像素／秒，中央差分）。
pub fn speed_series(v: &View) -> Vec<Obs<f64>> {
    let n = v.n();
    let mut out = vec![Obs::Unseen(Unseen::NoData); n];
    for (f, o) in out.iter_mut().enumerate().take(n.saturating_sub(1)).skip(1) {
        let dt = (v.t(f + 1) - v.t(f - 1)) as f64 / 1e6;
        if dt <= 0.0 {
            continue;
        }
        let mut best: Option<f64> = None;
        let mut reason = Unseen::NoData;
        for j in [Joint::LeftWrist, Joint::RightWrist] {
            match v.joint(f - 1, j).zip(v.joint(f + 1, j)) {
                Obs::Seen((a, b)) => {
                    let s = dist2(a, b) / dt;
                    best = Some(best.map_or(s, |x: f64| x.max(s)));
                }
                Obs::Unseen(r) => reason = r,
            }
        }
        *o = match best {
            Some(s) => Obs::Seen(s),
            None => Obs::Unseen(reason),
        };
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwingParams {
    /// 有身高時的絕對門檻（身高／秒）；暫定
    pub abs_thr_body_per_s: f64,
    pub min_dist_s: f64,
    /// 沒有身高時的自適應門檻：max(中位數 + k × MAD, 比例 × 高百分位)
    pub rel_q: f64,
    pub rel_frac: f64,
    pub k_mad: f64,
}

impl Default for SwingParams {
    fn default() -> Self {
        SwingParams { abs_thr_body_per_s: 3.0, min_dist_s: 0.4, rel_q: 0.99, rel_frac: 0.6, k_mad: 6.0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SwingPeaks {
    pub peaks: Vec<(TimeUs, f64)>,
    pub threshold_px_s: f64,
    /// true：用身高換算的絕對門檻；false：自適應門檻（例如只有手腕資料時）
    pub body_normalized: bool,
}

pub fn swing_peaks(v: &View, speed: &[Obs<f64>], p: &SwingParams) -> SwingPeaks {
    let vals: Vec<f64> = speed.iter().map(|o| o.get().unwrap_or(f64::NAN)).collect();
    let body = v.median_body_px(0..v.n());
    let (thr, normalized) = match body {
        Some(b) => (p.abs_thr_body_per_s * b, true),
        None => {
            let mut finite: Vec<f64> = vals.iter().copied().filter(|x| x.is_finite()).collect();
            let med = median(&mut finite.clone()).unwrap_or(0.0);
            let m = mad(&finite, med);
            let pct = percentile(&mut finite, p.rel_q).unwrap_or(0.0);
            ((med + p.k_mad * m).max(p.rel_frac * pct), false)
        }
    };
    let min_dist = (p.min_dist_s * v.store.fps).round().max(1.0) as usize;
    let peaks = find_peaks(&vals, thr, min_dist).into_iter().map(|i| (v.t(i), vals[i] / thr.max(1e-9))).collect();
    SwingPeaks { peaks, threshold_px_s: thr, body_normalized: normalized }
}
