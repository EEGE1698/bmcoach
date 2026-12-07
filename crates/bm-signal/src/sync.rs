//! 多機位聲音對時（§13.1）。
//!
//! 兩段式：先用「起音強度包絡」（1 ms 解析度）在大範圍找粗略位移，對麥克風距離、增益不同比較穩；
//! 再用原始波形在 ±2 ms 內細找到取樣點以下。結果的符號慣例見 [`SyncEstimate`]。
//! 傳播延遲（聲音每公尺約 3 ms）要另外依機位幾何扣除，這裡不處理。

use rustfft::{num_complex::Complex, FftPlanner};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SyncEstimate {
    /// 同一事件在 B 的時間減在 A 的時間（取樣點，可為小數）。正值＝B 比 A 早開始錄。
    pub offset_samples: f64,
    pub offset_us: f64,
    /// 峰值對旁瓣比（越大越可信）
    pub psr: f64,
    /// 0–1 的可信度（由 psr 換算）
    pub confidence: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DriftEstimate {
    pub offset_us_at_zero: f64,
    pub drift_ppm: f64,
    pub residual_us: f64,
    pub windows_used: usize,
}

/// FFT 互相關：回傳 `lag ∈ [lag_min, lag_max]` 的 `c[lag] = Σ a[n]·b[n+lag]`。
pub fn xcorr_fft(a: &[f32], b: &[f32], lag_min: i64, lag_max: i64) -> Vec<f64> {
    let n = (a.len() + b.len()).next_power_of_two().max(2);
    let mut planner = FftPlanner::<f64>::new();
    let fwd = planner.plan_fft_forward(n);
    let inv = planner.plan_fft_inverse(n);
    let mut fa: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(a.get(i).copied().unwrap_or(0.0) as f64, 0.0)).collect();
    let mut fb: Vec<Complex<f64>> = (0..n).map(|i| Complex::new(b.get(i).copied().unwrap_or(0.0) as f64, 0.0)).collect();
    fwd.process(&mut fa);
    fwd.process(&mut fb);
    let mut prod: Vec<Complex<f64>> = fa.iter().zip(&fb).map(|(x, y)| x.conj() * y).collect();
    inv.process(&mut prod);
    let scale = 1.0 / n as f64;
    (lag_min..=lag_max)
        .map(|k| {
            let idx = if k >= 0 { k as usize % n } else { (n as i64 + k).rem_euclid(n as i64) as usize };
            prod[idx].re * scale
        })
        .collect()
}

/// 峰值位置（拋物線內插到小數）、峰值、峰值對旁瓣比。
pub fn peak(c: &[f64], exclude: usize) -> Option<(f64, f64, f64)> {
    let (i, &pk) = c.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    let frac = if i > 0 && i + 1 < c.len() {
        let (y0, y1, y2) = (c[i - 1], c[i], c[i + 1]);
        let d = y0 - 2.0 * y1 + y2;
        if d.abs() > 1e-15 {
            (0.5 * (y0 - y2) / d).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let side: Vec<f64> = c.iter().enumerate().filter(|(j, _)| j.abs_diff(i) > exclude).map(|(_, v)| *v).collect();
    let psr = if side.len() > 2 {
        let m = side.iter().sum::<f64>() / side.len() as f64;
        let sd = (side.iter().map(|v| (v - m).powi(2)).sum::<f64>() / side.len() as f64).sqrt();
        if sd > 1e-15 {
            (pk - m) / sd
        } else {
            f64::INFINITY
        }
    } else {
        0.0
    };
    Some((i as f64 + frac, pk, psr))
}

/// 起音強度包絡：高通（一階差分）後每 `hop` 個取樣的 RMS，取對數後的正向差分。
pub fn onset_envelope(x: &[f32], hop: usize) -> Vec<f32> {
    let hop = hop.max(1);
    let n = x.len() / hop;
    let mut rms = Vec::with_capacity(n);
    for i in 0..n {
        let s = i * hop;
        let mut acc = 0.0f64;
        for j in s.max(1)..s + hop {
            let d = (x[j] - x[j - 1]) as f64;
            acc += d * d;
        }
        rms.push((acc / hop as f64).sqrt());
    }
    let mut env = vec![0.0f32; n];
    for i in 1..n {
        let d = (1e-6 + rms[i]).ln() - (1e-6 + rms[i - 1]).ln();
        env[i] = d.max(0.0) as f32;
    }
    let m = env.iter().map(|v| *v as f64).sum::<f64>() / n.max(1) as f64;
    env.iter().map(|v| (*v as f64 - m) as f32).collect()
}

/// 兩段式估計整體位移。`max_lag_s`：允許的最大位移（秒）。
pub fn estimate_offset(a: &[f32], b: &[f32], sample_rate: u32, max_lag_s: f64) -> Option<SyncEstimate> {
    let sr = sample_rate as f64;
    let hop = (sample_rate / 1000).max(1) as usize;
    let ea = onset_envelope(a, hop);
    let eb = onset_envelope(b, hop);
    if ea.len() < 16 || eb.len() < 16 {
        return None;
    }
    let max_lag_env = (max_lag_s * sr / hop as f64).ceil() as i64;
    let c = xcorr_fft(&ea, &eb, -max_lag_env, max_lag_env);
    let (pos, _, psr) = peak(&c, 20)?;
    let coarse = ((pos - max_lag_env as f64) * hop as f64).round() as i64;
    let fine = refine(a, b, coarse, 2 * hop as i64, (20.0 * sr) as usize)?;
    Some(SyncEstimate {
        offset_samples: fine,
        offset_us: fine / sr * 1e6,
        psr,
        confidence: ((psr - 3.0) / 7.0).clamp(0.0, 1.0),
    })
}

/// 在 `coarse ± radius` 內用高通後的原始波形細找；挑 A 裡能量最大的一段（最長 `seg_len`）。
fn refine(a: &[f32], b: &[f32], coarse: i64, radius: i64, seg_len: usize) -> Option<f64> {
    let hp = |x: &[f32]| -> Vec<f32> { (0..x.len()).map(|i| if i == 0 { 0.0 } else { x[i] - x[i - 1] }).collect() };
    let (ha, hb) = (hp(a), hp(b));
    let len = seg_len.min(ha.len());
    // 能量最大的一段
    let step = (len / 4).max(1);
    let mut best = (0usize, -1.0f64);
    let mut s = 0;
    while s + len <= ha.len() {
        let e: f64 = ha[s..s + len].iter().map(|v| (*v as f64).powi(2)).sum();
        if e > best.1 {
            best = (s, e);
        }
        s += step;
    }
    let start = best.0;
    let mut c = Vec::with_capacity((2 * radius + 1) as usize);
    for lag in (coarse - radius)..=(coarse + radius) {
        let mut acc = 0.0f64;
        for n in start..start + len {
            let m = n as i64 + lag;
            if m >= 0 && (m as usize) < hb.len() {
                acc += ha[n] as f64 * hb[m as usize] as f64;
            }
        }
        c.push(acc);
    }
    let (pos, _, _) = peak(&c, 2)?;
    Some(coarse as f64 - radius as f64 + pos)
}

/// 分段估計位移，擬合「位移隨時間的直線」得到時鐘漂移。
pub fn estimate_drift(
    a: &[f32],
    b: &[f32],
    sample_rate: u32,
    coarse_offset_samples: f64,
    window_s: f64,
    hop_s: f64,
) -> Option<DriftEstimate> {
    let sr = sample_rate as f64;
    let win = (window_s * sr) as usize;
    let hop = (hop_s * sr).max(1.0) as usize;
    let mut pts: Vec<(f64, f64)> = Vec::new();
    let mut s = 0usize;
    while s + win <= a.len() {
        let seg = &a[s..s + win];
        let energy: f64 = seg.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / win as f64;
        if energy > 1e-8 {
            // 粗對齊已經準到幾毫秒內；只在 ±20 ms 內細找（時鐘差 100 ppm、3 分鐘也才 18 ms）
            let lo = s as i64 + coarse_offset_samples.round() as i64 - (0.02 * sr) as i64;
            if lo >= 0 && (lo as usize) + win + (0.04 * sr) as usize <= b.len() {
                let bseg = &b[lo as usize..lo as usize + win + (0.04 * sr) as usize];
                if let Some(local) = refine(seg, bseg, (0.02 * sr) as i64, (0.02 * sr) as i64, win) {
                    let off = lo as f64 + local - s as f64;
                    pts.push((s as f64 / sr, off));
                }
            }
        }
        s += hop;
    }
    if pts.len() < 2 {
        return None;
    }
    let mut use_pts = pts.clone();
    for _ in 0..3 {
        let (a0, a1) = line_fit(&use_pts)?;
        let res: Vec<f64> = use_pts.iter().map(|(t, y)| (y - (a0 + a1 * t)).abs()).collect();
        let mut sorted = res.clone();
        let med = bm_core::math::median(&mut sorted).unwrap_or(0.0);
        let thr = (3.0 * med).max(2.0);
        let kept: Vec<(f64, f64)> = use_pts.iter().zip(&res).filter(|(_, r)| **r <= thr).map(|(p, _)| *p).collect();
        if kept.len() < 2 || kept.len() == use_pts.len() {
            break;
        }
        use_pts = kept;
    }
    let (a0, a1) = line_fit(&use_pts)?;
    let resid = (use_pts.iter().map(|(t, y)| (y - (a0 + a1 * t)).powi(2)).sum::<f64>() / use_pts.len() as f64).sqrt();
    Some(DriftEstimate {
        offset_us_at_zero: a0 / sr * 1e6,
        drift_ppm: a1 / sr * 1e6,
        residual_us: resid / sr * 1e6,
        windows_used: use_pts.len(),
    })
}

fn line_fit(p: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = p.len() as f64;
    let mx = p.iter().map(|q| q.0).sum::<f64>() / n;
    let my = p.iter().map(|q| q.1).sum::<f64>() / n;
    let sxx: f64 = p.iter().map(|q| (q.0 - mx).powi(2)).sum();
    if sxx < 1e-12 {
        return None;
    }
    let sxy: f64 = p.iter().map(|q| (q.0 - mx) * (q.1 - my)).sum();
    let a1 = sxy / sxx;
    Some((my - a1 * mx, a1))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f32 / (1u64 << 31) as f32) * 2.0 - 1.0
        }
    }

    fn clicks(len: usize, sr: u32, times: &[f64], seed: u64, gain: f32) -> Vec<f32> {
        let mut r = Lcg(seed);
        let mut x: Vec<f32> = (0..len).map(|_| 0.01 * r.next()).collect();
        let mut burst = Lcg(99);
        let shape: Vec<f32> = (0..(0.012 * sr as f64) as usize).map(|i| burst.next() * (-(i as f32) / (0.003 * sr as f32)).exp()).collect();
        for t in times {
            let s = (t * sr as f64) as usize;
            for (i, v) in shape.iter().enumerate() {
                if s + i < len {
                    x[s + i] += gain * v;
                }
            }
        }
        x
    }

    #[test]
    fn recovers_offset_within_a_sample() {
        let sr = 16000;
        let times = [1.0, 2.3, 3.1, 4.7, 5.2, 7.9, 9.4];
        let a = clicks(sr as usize * 11, sr, &times, 1, 0.6);
        let shift = 0.2471; // B 早 0.2471 s 開始錄
        let tb: Vec<f64> = times.iter().map(|t| t + shift).collect();
        let b = clicks(sr as usize * 11, sr, &tb, 2, 0.3);
        let est = estimate_offset(&a, &b, sr, 2.0).unwrap();
        let truth = shift * sr as f64;
        assert!((est.offset_samples - truth).abs() < 1.0, "est={} truth={}", est.offset_samples, truth);
        assert!(est.confidence > 0.5, "conf={}", est.confidence);
    }

    #[test]
    fn negative_offset() {
        let sr = 16000;
        let times = [1.5, 2.2, 3.9, 5.1, 6.6, 8.0];
        let a = clicks(sr as usize * 10, sr, &times, 3, 0.5);
        let tb: Vec<f64> = times.iter().map(|t| t - 0.6).collect();
        let b = clicks(sr as usize * 10, sr, &tb, 4, 0.5);
        let est = estimate_offset(&a, &b, sr, 2.0).unwrap();
        assert!((est.offset_samples + 0.6 * sr as f64).abs() < 1.0, "est={}", est.offset_samples);
    }

    #[test]
    fn drift_is_measured() {
        let sr = 8000;
        let times: Vec<f64> = (0..60).map(|i| 1.0 + i as f64 * 0.97).collect();
        let a = clicks(sr as usize * 62, sr, &times, 5, 0.6);
        let ppm = 120.0;
        let tb: Vec<f64> = times.iter().map(|t| t * (1.0 + ppm * 1e-6) + 0.1).collect();
        let b = clicks(sr as usize * 63, sr, &tb, 6, 0.6);
        let d = estimate_drift(&a, &b, sr, 0.1 * sr as f64, 4.0, 4.0).unwrap();
        assert!((d.drift_ppm - ppm).abs() < 15.0, "drift={}", d.drift_ppm);
        assert!((d.offset_us_at_zero - 100_000.0).abs() < 300.0, "off={}", d.offset_us_at_zero);
    }
}
