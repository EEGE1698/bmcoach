//! 擊球聲偵測：高頻帶的頻譜通量＋自適應門檻，最後在原始波形上細找到約 1 ms。

use bm_core::math::{mad, median};
use bm_core::time::TimeUs;
use rustfft::{num_complex::Complex, FftPlanner};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OnsetParams {
    pub frame: usize,
    pub hop: usize,
    pub f_lo: f64,
    pub f_hi: f64,
    /// 門檻＝局部中位數＋k × MAD
    pub k_mad: f64,
    pub median_window_s: f64,
    pub min_interval_s: f64,
}

impl OnsetParams {
    pub fn for_rate(sr: u32) -> Self {
        let frame = ((sr as f64 * 0.032) as usize).next_power_of_two().max(64);
        OnsetParams { frame, hop: frame / 4, f_lo: 1500.0, f_hi: 7000.0, k_mad: 6.0, median_window_s: 0.6, min_interval_s: 0.08 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Onset {
    pub t_us: TimeUs,
    /// 通量／門檻
    pub strength: f64,
}

pub fn detect(x: &[f32], sr: u32, p: &OnsetParams) -> Vec<Onset> {
    let n_frames = if x.len() > p.frame { (x.len() - p.frame) / p.hop + 1 } else { 0 };
    if n_frames < 3 {
        return Vec::new();
    }
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(p.frame);
    let window: Vec<f32> =
        (0..p.frame).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / p.frame as f32).cos()).collect();
    let bin_hz = sr as f64 / p.frame as f64;
    let lo = (p.f_lo / bin_hz).floor() as usize;
    let hi = ((p.f_hi.min(sr as f64 / 2.0 - bin_hz)) / bin_hz).ceil() as usize;
    let hi = hi.min(p.frame / 2).max(lo + 1);
    let mut prev = vec![0.0f32; hi - lo];
    let mut flux = vec![0.0f64; n_frames];
    let mut buf = vec![Complex::new(0.0f32, 0.0); p.frame];
    for (f, fl) in flux.iter_mut().enumerate() {
        let s = f * p.hop;
        for i in 0..p.frame {
            buf[i] = Complex::new(x[s + i] * window[i], 0.0);
        }
        fft.process(&mut buf);
        let mut acc = 0.0f64;
        for (k, pv) in prev.iter_mut().enumerate() {
            let m = buf[lo + k].norm();
            let d = m - *pv;
            if d > 0.0 {
                acc += d as f64;
            }
            *pv = m;
        }
        *fl = if f == 0 { 0.0 } else { acc };
    }
    let w = ((p.median_window_s * sr as f64 / p.hop as f64) / 2.0).ceil() as usize;
    let min_gap = ((p.min_interval_s * sr as f64) / p.hop as f64).ceil() as usize;
    let mut cands: Vec<(usize, f64)> = Vec::new();
    for i in 1..n_frames - 1 {
        let a = i.saturating_sub(w);
        let b = (i + w + 1).min(n_frames);
        let mut win: Vec<f64> = flux[a..b].to_vec();
        let med = median(&mut win).unwrap_or(0.0);
        let thr = med + p.k_mad * mad(&flux[a..b], med).max(1e-9);
        if flux[i] > thr && flux[i] >= flux[i - 1] && flux[i] >= flux[i + 1] {
            cands.push((i, flux[i] / thr));
        }
    }
    // 最小間隔：強的優先
    cands.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut chosen: Vec<(usize, f64)> = Vec::new();
    for c in cands {
        if chosen.iter().all(|k| k.0.abs_diff(c.0) >= min_gap) {
            chosen.push(c);
        }
    }
    chosen.sort_by_key(|c| c.0);
    chosen.into_iter().map(|(i, s)| Onset { t_us: refine_time(x, sr, i * p.hop, p), strength: s }).collect()
}

/// 在這一幀附近找波形一階差分包絡上升最快的位置。
fn refine_time(x: &[f32], sr: u32, frame_start: usize, p: &OnsetParams) -> TimeUs {
    let a = frame_start.saturating_sub(p.hop).max(1);
    let b = (frame_start + p.frame).min(x.len());
    let k = 5usize;
    let env: Vec<f32> = (a..b)
        .map(|i| {
            let lo = i.saturating_sub(k / 2).max(1);
            let hi = (i + k / 2 + 1).min(x.len());
            (lo..hi).map(|j| (x[j] - x[j - 1]).abs()).sum::<f32>() / (hi - lo) as f32
        })
        .collect();
    let peak_v = env.iter().cloned().fold(0.0f32, f32::max);
    let first = env.iter().position(|v| *v >= 0.5 * peak_v).unwrap_or(0);
    (((a + first) as f64 / sr as f64) * 1e6).round() as TimeUs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_clicks() {
        let sr = 16000u32;
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        };
        let mut x: Vec<f32> = (0..sr as usize * 6).map(|_| 0.01 * rnd()).collect();
        let times = [0.8, 1.9, 2.05, 3.3, 4.6];
        for t in times {
            let s = (t * sr as f64) as usize;
            for i in 0..200 {
                x[s + i] += 0.5 * rnd() * (-(i as f32) / 48.0).exp();
            }
        }
        let on = detect(&x, sr, &OnsetParams::for_rate(sr));
        assert_eq!(on.len(), times.len(), "{on:?}");
        for (o, t) in on.iter().zip(times) {
            let err = (o.t_us as f64 / 1e6 - t).abs();
            assert!(err < 0.003, "誤差 {err}");
        }
    }
}
