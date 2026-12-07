//! 外掛：擊球聲偵測。

use bm_core::files::{OnsetRec, OnsetsFile};
use bm_core::plugin::{plugin_main, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use bm_signal::onset::{detect, OnsetParams};

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let src = job.require_path(kinds::AUDIO_SOURCE)?;
    // 一次 60 秒、前後重疊 2 秒地找（兩小時的影片也不必整段放進記憶體）
    let (onsets, total, sr) = detect_streaming(&src)?;
    if total == 0 {
        return Err("沒有聲音資料（影片沒有音軌？）".into());
    }
    let duration_s = total as f64 / sr as f64;
    write_json(
        &job.out("audio_onsets.json"),
        &OnsetsFile {
            sample_rate: sr,
            duration_s,
            onsets: onsets.iter().map(|o| OnsetRec { t_us: o.t_us, strength: o.strength }).collect(),
        },
    )?;
    let mut res = PluginResult::ok()
        .produce(kinds::AUDIO_ONSETS, "audio_onsets.json", onset_quality(onsets.len()), 1.0, onsets.len() as u64)
        .message(format!("{:.1} 秒的聲音，找到 {} 個擊球聲候選（含隔壁場，之後跟揮拍比對篩掉）", duration_s, onsets.len()));
    if onsets.is_empty() {
        res = res.message("一個擊球聲都沒找到：聲音可能太小、格式有問題或沒錄到擊球。擊球事件會改用揮拍判斷");
    }
    Ok(res)
}

/// 找到 0 個擊球聲時，這份結果不可信（多半是聲音本身有問題），不能給高品質。
fn onset_quality(n: usize) -> f64 {
    if n == 0 {
        0.2
    } else {
        0.9
    }
}

/// 分段找擊球聲：每段 = 上一段最後 2 秒 + 新的 60 秒；每段只收中間那塊（前後各留 1 秒給下一段），段與段剛好接起來不重複。
fn detect_streaming(src: &std::path::Path) -> Result<(Vec<bm_signal::onset::Onset>, u64, u32), String> {
    let rate = bm_signal::audio::DEFAULT_RATE;
    let (chunk_s, ov_s) = (60.0, 2.0);
    let mut sr_seen = rate;
    let mut params: Option<OnsetParams> = None;
    let mut carry: Vec<f32> = Vec::new();
    let mut out: Vec<bm_signal::onset::Onset> = Vec::new();
    let mut total = 0u64;
    let mut first = true;
    bm_signal::audio::for_each_chunk(src, rate, (chunk_s * rate as f64) as usize, |sr, start, data, last| {
        sr_seen = sr;
        let ov = (ov_s * sr as f64) as usize;
        let p = params.get_or_insert_with(|| OnsetParams::for_rate(sr));
        let w0 = start - carry.len() as u64;
        let mut win = std::mem::take(&mut carry);
        win.extend_from_slice(data);
        let end = w0 + win.len() as u64;
        let lo = if first { w0 } else { w0 + (ov / 2) as u64 };
        let hi = if last { end } else { end.saturating_sub((ov / 2) as u64) };
        let to_us = |s: u64| (s as f64 * 1e6 / sr as f64).round() as i64;
        let (base_us, lo_us, hi_us) = (to_us(w0), to_us(lo), to_us(hi));
        for mut o in detect(&win, sr, p) {
            o.t_us += base_us;
            if o.t_us >= lo_us && o.t_us < hi_us {
                out.push(o);
            }
        }
        total = end;
        first = false;
        carry = win[win.len().saturating_sub(ov)..].to_vec();
        Ok(())
    })?;
    // 段落交界兩側可能各找到一個（間隔小於最小間隔）：留強的
    let min_gap = (params.map(|p| p.min_interval_s).unwrap_or(0.08) * 1e6) as i64;
    let mut merged: Vec<bm_signal::onset::Onset> = Vec::new();
    for o in out {
        match merged.last_mut() {
            Some(prev) if o.t_us - prev.t_us < min_gap => {
                if o.strength > prev.strength {
                    *prev = o;
                }
            }
            _ => merged.push(o),
        }
    }
    Ok((merged, total, sr_seen))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_onsets_is_low_quality() {
        assert!(onset_quality(0) < 0.5, "0 個擊球聲不能給高品質（以前 0.9）");
        assert!(onset_quality(12) >= 0.9);
    }

    /// 150 秒的聲音、擊球聲剛好落在分段交界附近：分段找的結果要跟整段一次找一樣。
    fn clicks_wav(path: &std::path::Path, rate: u32, times: &[f64]) {
        let n = (150.0 * rate as f64) as usize;
        let mut x = vec![0.0f32; n];
        let mut seed = 12345u64;
        for v in x.iter_mut() {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *v = ((seed >> 33) as f32 / (1u64 << 31) as f32 - 0.5) * 0.004;
        }
        for &t in times {
            let s = (t * rate as f64) as usize;
            for k in 0..400.min(n - s) {
                let e = (-(k as f32) / 60.0).exp();
                x[s + k] += 0.6 * e * ((k as f32) * 2.0 * std::f32::consts::PI * 4000.0 / rate as f32).sin();
            }
        }
        bm_signal::wav::write_i16(path, &x, rate).unwrap();
    }

    #[test]
    fn chunked_detection_matches_whole() {
        let dir = std::env::temp_dir().join(format!("bm-audio-chunk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("clicks.wav");
        let rate = 16000;
        let times = [5.0, 30.0, 58.9, 59.05, 59.6, 60.3, 61.2, 90.0, 117.5, 119.02, 120.4, 149.0];
        clicks_wav(&p, rate, &times);
        let (whole_x, sr) = bm_signal::wav::read(&p).unwrap().unwrap();
        let whole = detect(&whole_x, sr, &OnsetParams::for_rate(sr));
        let (chunked, total, sr2) = detect_streaming(&p).unwrap();
        assert_eq!(sr2, sr);
        assert_eq!(total as usize, whole_x.len());
        let a: Vec<i64> = whole.iter().map(|o| o.t_us / 1000).collect();
        let b: Vec<i64> = chunked.iter().map(|o| o.t_us / 1000).collect();
        for t in times {
            assert!(a.iter().any(|m| (m - (t * 1000.0) as i64).abs() < 5), "整段應該找到 {t} 秒：{a:?}");
        }
        assert_eq!(a, b, "分段結果跟整段不一樣");
    }

    #[test]
    fn ffmpeg_stream_matches_wav_when_available() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            return; // 沒有 ffmpeg 的環境略過
        }
        let dir = std::env::temp_dir().join(format!("bm-audio-ff-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("clicks.wav");
        clicks_wav(&wav, 16000, &[10.0, 59.5, 60.5, 100.0]);
        let m4a = dir.join("clicks.m4a");
        let st = std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&wav).args(["-c:a", "aac", "-b:a", "128k"]).arg(&m4a).status().unwrap();
        assert!(st.success());
        let (on, total, sr) = detect_streaming(&m4a).unwrap();
        assert_eq!(sr, 16000);
        assert!((total as f64 / 16000.0 - 150.0).abs() < 0.2, "長度 {}", total as f64 / 16000.0);
        let ms: Vec<i64> = on.iter().map(|o| o.t_us / 1000).collect();
        for t in [10_000i64, 59_500, 60_500, 100_000] {
            assert!(ms.iter().any(|m| (m - t).abs() < 30), "{t} ms 沒找到：{ms:?}");
        }
    }
}
