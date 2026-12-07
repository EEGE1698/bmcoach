//! 讀聲音：WAV 直接讀，其他（影片、mp3…）用 ffmpeg 轉成單聲道 float。從不修改原檔。

use std::path::Path;
use std::process::Command;

pub const DEFAULT_RATE: u32 = 16000;

pub fn is_wav(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("wav"))
}

/// 一段一段讀聲音（單聲道 float、取樣率 `rate`）：`f(取樣率, 起點樣本, 片段, 是不是最後一段)`。
/// 影片、mp3 等用 ffmpeg 串流解碼，記憶體只用兩段的量（多讀一段才知道哪段是最後）；WAV 直接讀。
pub fn for_each_chunk(path: &Path, rate: u32, chunk: usize, mut f: impl FnMut(u32, u64, &[f32], bool) -> Result<(), String>) -> Result<u32, String> {
    let chunk = chunk.max(1024);
    if let Some((x, sr)) = read_wav_natively(path)? {
        let n = x.len();
        let mut s = 0usize;
        loop {
            let e = (s + chunk).min(n);
            f(sr, s as u64, &x[s..e], e >= n)?;
            if e >= n {
                return Ok(sr);
            }
            s = e;
        }
    }
    use std::io::Read;
    // file: 前綴：路徑一定當成本機檔案（不會被當成網址或 ffmpeg 的特殊來源）
    let mut input = std::ffi::OsString::from("file:");
    input.push(path.as_os_str());
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&input)
        // aresample first_pts=0：音軌起點晚於影片時補上靜音，第 0 個樣本＝檔案時間 0（不然剪過的檔會差到數百毫秒）
        .args(["-vn", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", &rate.to_string(), "-f", "f32le", "-"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("無法執行 ffmpeg（沒有安裝或不在 PATH）：{e}"))?;
    let mut out = child.stdout.take().ok_or("ffmpeg 沒有輸出")?;
    let mut err = child.stderr.take().ok_or("ffmpeg 沒有錯誤輸出")?;
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let mut read_chunk = |buf: &mut Vec<u8>| -> Result<Vec<f32>, String> {
        buf.clear();
        buf.resize(chunk * 4, 0);
        let mut got = 0usize;
        while got < buf.len() {
            match out.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("讀 ffmpeg 輸出失敗：{e}")),
            }
        }
        Ok(buf[..got - got % 4].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect())
    };
    let mut buf = Vec::new();
    let mut cur = read_chunk(&mut buf)?;
    let mut start = 0u64;
    let mut result = Ok(());
    while !cur.is_empty() {
        let next = read_chunk(&mut buf)?;
        if let Err(e) = f(rate, start, &cur, next.is_empty()) {
            result = Err(e);
            break;
        }
        start += cur.len() as u64;
        cur = next;
    }
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|e| format!("ffmpeg 執行失敗：{e}"))?;
    let msg = err_thread.join().unwrap_or_default();
    result?;
    if !status.success() {
        return Err(format!("ffmpeg 抽音失敗：{}", msg.trim()));
    }
    Ok(rate)
}

/// 用 ffmpeg 抽出整段單聲道 float（取樣率 `rate`）。邊讀邊轉，不另外留一份原始位元組。
pub fn extract_with_ffmpeg(path: &Path, rate: u32) -> Result<(Vec<f32>, u32), String> {
    let mut all = Vec::new();
    let sr = for_each_chunk(path, rate, rate as usize * 30, |_, _, x, _| {
        all.extend_from_slice(x);
        Ok(())
    })?;
    Ok((all, sr))
}

/// WAV 自己讀得懂就自己讀（保留原生取樣率）；不是 WAV、或 WAV 裡是少見的格式，交給 ffmpeg。
fn read_wav_natively(path: &Path) -> Result<Option<(Vec<f32>, u32)>, String> {
    if is_wav(path) {
        crate::wav::read(path)
    } else {
        Ok(None)
    }
}

/// WAV 或任何 ffmpeg 讀得懂的檔案。WAV 保留原生取樣率；其他一律 `DEFAULT_RATE`。
pub fn read_any(path: &Path) -> Result<(Vec<f32>, u32), String> {
    match read_wav_natively(path)? {
        Some(x) => Ok(x),
        None => extract_with_ffmpeg(path, DEFAULT_RATE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have_ffmpeg() -> bool {
        Command::new("ffmpeg").arg("-version").output().map(|o| o.status.success()).unwrap_or(false)
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bm-audio-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 0.5 秒處一個擊球聲的 16 kHz WAV（共 3 秒）。
    fn click_wav(p: &Path) {
        let sr = 16000usize;
        let mut x = vec![0.0f32; 3 * sr];
        for (i, v) in x.iter_mut().enumerate().skip(sr / 2).take(96) {
            *v = 0.8 * (-((i - sr / 2) as f32) / 20.0).exp() * if i % 2 == 0 { 1.0 } else { -1.0 };
        }
        crate::wav::write_i16(p, &x, sr as u32).unwrap();
    }

    fn peak_time_s(x: &[f32], sr: u32) -> f64 {
        let (i, _) = x.iter().enumerate().fold((0, 0.0f32), |a, (i, v)| if v.abs() > a.1 { (i, v.abs()) } else { a });
        i as f64 / sr as f64
    }

    /// 影片的音軌晚 0.5 秒才開始：抽出來的聲音第 0 個樣本要對到檔案時間 0（擊球聲在 1.0 秒，不是 0.5 秒）。
    #[test]
    fn audio_track_start_time_is_kept() {
        if !have_ffmpeg() {
            return;
        }
        let d = tmp("offset");
        let wav = d.join("click.wav");
        click_wav(&wav);
        let mp4 = d.join("av.mp4");
        let st = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=black:s=64x64:r=30:d=4", "-itsoffset", "0.5", "-i"])
            .arg(&wav)
            .args(["-map", "0:v", "-map", "1:a", "-c:v", "mpeg4", "-c:a", "aac", "-shortest"])
            .arg(&mp4)
            .status()
            .unwrap();
        assert!(st.success());
        let (x, sr) = read_any(&mp4).unwrap();
        let t = peak_time_s(&x, sr);
        assert!((t - 1.0).abs() < 0.03, "擊球聲應該在 1.0 秒（音軌起點 0.5 ＋ 0.5），讀到 {t:.3} 秒");
    }

    /// WAV 裡是 ffmpeg 才讀得懂的格式（μ-law）：自動改用 ffmpeg，不能回「不支援」。
    #[test]
    fn unusual_wav_falls_back_to_ffmpeg() {
        if !have_ffmpeg() {
            return;
        }
        let d = tmp("mulaw");
        let wav = d.join("click.wav");
        click_wav(&wav);
        let mu = d.join("mulaw.wav");
        let st = Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(&wav).args(["-c:a", "pcm_mulaw"]).arg(&mu).status().unwrap();
        assert!(st.success());
        let (x, sr) = read_any(&mu).unwrap();
        assert!((peak_time_s(&x, sr) - 0.5).abs() < 0.01);
    }
}
