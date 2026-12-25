//! 最小的 WAV 讀寫：整數 PCM 8／16／24／32-bit、float 32／64-bit（含 WAVE_FORMAT_EXTENSIBLE）；多聲道混成單聲道。
//! 其他格式（ADPCM、μ-law…）回 `None`，由呼叫端改用 ffmpeg。

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

/// 讀 WAV。`Ok(None)`：是 WAV，但格式不在上面的清單裡（交給 ffmpeg）。
pub fn read(path: &Path) -> Result<Option<(Vec<f32>, u32)>, String> {
    let mut buf = Vec::new();
    BufReader::new(File::open(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?)
        .read_to_end(&mut buf)
        .map_err(|e| format!("讀取 {} 失敗：{e}", path.display()))?;
    parse(&buf).map_err(|e| format!("{}：{e}", path.display()))
}

/// 每個樣本的解碼方式
#[derive(Clone, Copy)]
enum Codec {
    Int(u16),
    Float(u16),
}

pub fn parse(b: &[u8]) -> Result<Option<(Vec<f32>, u32)>, String> {
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err("不是 WAV 檔".into());
    }
    let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
    let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    let mut pos = 12;
    // (解碼方式；None＝認不得), 聲道數, 取樣率
    let mut fmt: Option<(Option<Codec>, u16, u32)> = None;
    while pos + 8 <= b.len() {
        let id = &b[pos..pos + 4];
        let size = u32_at(pos + 4) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if size < 16 || body + 16 > b.len() {
                return Err("檔案不完整（fmt 區塊被截斷）".into());
            }
            let (mut format, channels, rate, bits) = (u16_at(body), u16_at(body + 2), u32_at(body + 4), u16_at(body + 14));
            if rate == 0 {
                // 後面算時間要除以取樣率：0 會變成無限大或 NaN，一路傳到擊球時間
                return Err("取樣率是 0（檔案損毀）".into());
            }
            if format == 0xFFFE {
                // WAVE_FORMAT_EXTENSIBLE：真正的格式碼在子格式 GUID 的前 2 位元組（本體偏移 24）
                if size < 40 || body + 26 > b.len() {
                    return Err("檔案不完整（fmt 擴充區塊被截斷）".into());
                }
                format = u16_at(body + 24);
            }
            let codec = match (format, bits) {
                (1, 8 | 16 | 24 | 32) => Some(Codec::Int(bits)),
                (3, 32 | 64) => Some(Codec::Float(bits)),
                _ => None,
            };
            fmt = Some((codec, channels.max(1), rate));
        } else if id == b"data" {
            let (codec, channels, rate) = fmt.ok_or("data 之前沒有 fmt")?;
            let Some(codec) = codec else { return Ok(None) };
            // 長度 0 或超過檔尾（錄音沒正常收尾）：讀到檔尾
            let end = if size == 0 || body + size > b.len() { b.len() } else { body + size };
            let data = &b[body.min(b.len())..end];
            let samples: Vec<f32> = match codec {
                Codec::Int(8) => data.iter().map(|&v| (v as f32 - 128.0) / 128.0).collect(),
                Codec::Int(16) => data.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect(),
                Codec::Int(24) => data.chunks_exact(3).map(|c| (i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8) as f32 / 8_388_608.0).collect(),
                Codec::Int(_) => data.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0).collect(),
                Codec::Float(64) => data.chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().expect("8 位元組")) as f32).collect(),
                Codec::Float(_) => data.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect(),
            };
            let ch = channels as usize;
            let mono = samples.chunks(ch).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
            return Ok(Some((mono, rate)));
        }
        pos = body.saturating_add(size).saturating_add(size & 1);
    }
    Err("找不到 data 區塊（檔案不完整？）".into())
}

/// 寫 16-bit 單聲道 WAV（示範資料用）。
pub fn write_i16(path: &Path, samples: &[f32], rate: u32) -> Result<(), String> {
    let mut w = BufWriter::new(File::create(path).map_err(|e| format!("無法建立 {}：{e}", path.display()))?);
    let data_len = (samples.len() * 2) as u32;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes());
    h.extend_from_slice(&rate.to_le_bytes());
    h.extend_from_slice(&(rate * 2).to_le_bytes());
    h.extend_from_slice(&2u16.to_le_bytes());
    h.extend_from_slice(&16u16.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    w.write_all(&h).map_err(|e| e.to_string())?;
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        w.write_all(&v.to_le_bytes()).map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("wav-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.wav");
        let s: Vec<f32> = (0..100).map(|i| (i as f32 / 100.0) - 0.5).collect();
        super::write_i16(&p, &s, 16000).unwrap();
        let (r, rate) = super::read(&p).unwrap().unwrap();
        assert_eq!(rate, 16000);
        assert_eq!(r.len(), 100);
        assert!((r[10] - s[10]).abs() < 1e-3);
    }

    /// 組一個 WAV：`fmt_body` 是 fmt 區塊本體，`data_len` 是 data 區塊宣告的長度（可以故意寫錯）。
    fn wav_bytes(fmt_body: &[u8], data: &[u8], data_len: u32) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(4u32 + 8 + fmt_body.len() as u32 + 8 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&(fmt_body.len() as u32).to_le_bytes());
        b.extend_from_slice(fmt_body);
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.extend_from_slice(data);
        b
    }

    fn fmt_body(format: u16, channels: u16, rate: u32, bits: u16, sub: Option<u16>) -> Vec<u8> {
        let mut f = Vec::new();
        let align = channels * bits / 8;
        f.extend_from_slice(&format.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&rate.to_le_bytes());
        f.extend_from_slice(&(rate * align as u32).to_le_bytes());
        f.extend_from_slice(&align.to_le_bytes());
        f.extend_from_slice(&bits.to_le_bytes());
        if let Some(code) = sub {
            // WAVE_FORMAT_EXTENSIBLE：cbSize 22、有效位元、聲道遮罩、子格式 GUID（前 2 位元組是格式碼）
            f.extend_from_slice(&22u16.to_le_bytes());
            f.extend_from_slice(&bits.to_le_bytes());
            f.extend_from_slice(&4u32.to_le_bytes());
            f.extend_from_slice(&code.to_le_bytes());
            f.extend_from_slice(&[0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);
        }
        f
    }

    fn close(a: &[f32], b: &[f32]) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// ffmpeg 的 pcm_s32le 寫成 0xFFFE＋整數子格式；以前被當 float 讀成 1e36 的雜訊。
    #[test]
    fn extensible_32bit_integer_is_read_as_integer() {
        let ints: [i32; 3] = [0, 1 << 30, -(1 << 30)];
        let data: Vec<u8> = ints.iter().flat_map(|v| v.to_le_bytes()).collect();
        let b = wav_bytes(&fmt_body(0xFFFE, 1, 48000, 32, Some(1)), &data, data.len() as u32);
        let (x, sr) = super::parse(&b).unwrap().expect("要直接讀得懂");
        assert_eq!(sr, 48000);
        assert!(close(&x, &[0.0, 0.5, -0.5]), "{x:?}");
        // 同樣 0xFFFE、子格式 float
        let fl: Vec<u8> = [0.25f32, -0.75].iter().flat_map(|v| v.to_le_bytes()).collect();
        let b = wav_bytes(&fmt_body(0xFFFE, 1, 16000, 32, Some(3)), &fl, fl.len() as u32);
        assert!(close(&super::parse(&b).unwrap().unwrap().0, &[0.25, -0.75]));
    }

    /// 損毀的檔案把取樣率寫成 0：要說清楚是壞檔，不能回傳 0 讓後面除以 0。
    #[test]
    fn zero_sample_rate_is_refused() {
        let b = wav_bytes(&fmt_body(1, 1, 0, 16, None), &[0, 0, 0, 0], 4);
        let e = super::parse(&b).unwrap_err();
        assert!(e.contains("取樣率"), "{e}");
    }

    #[test]
    fn pcm_8_and_24_bit_are_supported() {
        let b = wav_bytes(&fmt_body(1, 1, 8000, 8, None), &[128, 255, 0], 3);
        assert!(close(&super::parse(&b).unwrap().unwrap().0, &[0.0, 127.0 / 128.0, -1.0]));
        let d24: Vec<u8> = [0i32, 1 << 22, -(1 << 22)].iter().flat_map(|v| v.to_le_bytes()[..3].to_vec()).collect();
        let b = wav_bytes(&fmt_body(0xFFFE, 1, 48000, 24, Some(1)), &d24, d24.len() as u32);
        assert!(close(&super::parse(&b).unwrap().unwrap().0, &[0.0, 0.5, -0.5]));
    }

    /// 錄音沒正常收尾：data 長度寫 0（或比檔案還長），要讀到檔尾，不能回空的。
    #[test]
    fn data_length_zero_or_too_long_reads_to_end() {
        let d: Vec<u8> = [1000i16, -1000].iter().flat_map(|v| v.to_le_bytes()).collect();
        for len in [0u32, 0xFFFF_FFFF] {
            let b = wav_bytes(&fmt_body(1, 1, 16000, 16, None), &d, len);
            assert_eq!(super::parse(&b).unwrap().unwrap().0.len(), 2, "data 長度 {len:#x}");
        }
    }

    /// 截斷的檔案要回「不完整」，不能 panic。
    #[test]
    fn truncated_file_is_an_error_not_a_panic() {
        let full = wav_bytes(&fmt_body(1, 1, 16000, 16, None), &[0, 0], 2);
        for cut in [20usize, 30, 34] {
            let r = std::panic::catch_unwind(|| super::parse(&full[..cut]));
            let r = r.unwrap_or_else(|_| panic!("截到 {cut} 位元組就 panic"));
            assert!(r.is_err(), "截到 {cut} 位元組應該回錯誤");
        }
    }

    /// 直接讀不懂的格式（例：ADPCM）回 None，讓呼叫端改用 ffmpeg。
    #[test]
    fn unknown_format_asks_for_ffmpeg() {
        let b = wav_bytes(&fmt_body(2, 1, 16000, 4, None), &[0, 0], 2);
        assert!(super::parse(&b).unwrap().is_none());
    }
}
