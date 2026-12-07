//! 改取樣率：降頻前先做零相位低通（避免混疊），再線性內插。只給對時這類用途（不追求音質）。

use crate::filter::{butter2_lowpass, filtfilt};

/// 把 `x`（取樣率 `from`）改成取樣率 `to`。
pub fn to_rate(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() || from == 0 || to == 0 {
        return x.to_vec();
    }
    let src: Vec<f64> = if to < from {
        // 截止頻率在新取樣率的 0.45 倍；兩次二階（四階效果）比較乾淨
        let lp = butter2_lowpass(0.45 * to as f64, from as f64);
        let once = filtfilt(&lp, &x.iter().map(|&v| v as f64).collect::<Vec<_>>());
        filtfilt(&lp, &once)
    } else {
        x.iter().map(|&v| v as f64).collect()
    };
    let n_out = ((x.len() as f64) * to as f64 / from as f64).floor() as usize;
    let ratio = from as f64 / to as f64;
    (0..n_out)
        .map(|i| {
            let p = i as f64 * ratio;
            let k = p.floor() as usize;
            let f = p - k as f64;
            let a = src[k.min(src.len() - 1)];
            let b = src[(k + 1).min(src.len() - 1)];
            (a + (b - a) * f) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_time_survives_downsampling() {
        let mut x = vec![0.0f32; 48000];
        for (i, v) in x.iter_mut().enumerate().skip(24000).take(200) {
            *v = (-((i - 24000) as f32) / 40.0).exp();
        }
        let y = to_rate(&x, 48000, 16000);
        assert_eq!(y.len(), 16000);
        let (k, _) = y.iter().enumerate().fold((0, 0.0f32), |a, (i, v)| if v.abs() > a.1 { (i, v.abs()) } else { a });
        let t = k as f64 / 16000.0;
        assert!((t - 0.5).abs() < 0.001, "擊球聲應該還在 0.5 秒：{t}");
    }

    #[test]
    fn same_rate_is_unchanged() {
        let x = vec![0.1f32, 0.2, 0.3];
        assert_eq!(to_rate(&x, 16000, 16000), x);
    }
}
