//! 快取用的指紋：判斷「輸入有沒有變」與「上次的輸出還在不在、有沒有被改過」。
//!
//! - 檔案：256 MB 以下整個檔案都算雜湊（骨架 JSONL、骨架檔、聲音都在這個範圍）。
//!   更大的（通常是影片）為了速度只抽樣：大小＋修改時間＋頭尾各 1 MB＋中間 64 段。
//!   漏看的唯一情況：內容改了、大小和修改時間都沒變、改的地方又剛好不在抽樣處。
//! - 資料夾沒看完（超過 2 萬項或 8 層）：指紋每次都不同，不沿用快取。
//! - 資料夾：遞迴列出每個檔案的相對路徑與指紋（例：Good-Badminton 輸出資料夾裡的 detections.jsonl 改了也會發現）
//! - 清單檔（JSON 陣列，內容是路徑）：清單本身＋清單裡每個檔案

use bm_core::sha256::Sha256;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::SystemTime;

const FULL_LIMIT: u64 = 256 * 1024 * 1024;
const EDGE: u64 = 1024 * 1024;
const SAMPLE: u64 = 64 * 1024;
const N_SAMPLES: u64 = 64;
const MAX_ENTRIES: usize = 20_000;
const MAX_DEPTH: usize = 8;

fn mtime_ns(md: &std::fs::Metadata) -> u128 {
    md.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0)
}

fn file_fp(p: &Path, md: &std::fs::Metadata) -> String {
    let len = md.len();
    let mut h = Sha256::new();
    let mut read = || -> std::io::Result<()> {
        let mut f = std::fs::File::open(p)?;
        if len <= FULL_LIMIT {
            // 串流讀完整個檔案，不一次載進記憶體
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    return Ok(());
                }
                h.update(&buf[..n]);
            }
        }
        let mut buf = vec![0u8; EDGE as usize];
        let mut take = |f: &mut std::fs::File, off: u64, n: u64| -> std::io::Result<()> {
            f.seek(SeekFrom::Start(off))?;
            f.read_exact(&mut buf[..n as usize])?;
            h.update(&buf[..n as usize]);
            Ok(())
        };
        take(&mut f, 0, EDGE)?;
        for k in 1..=N_SAMPLES {
            take(&mut f, (len - SAMPLE) * k / (N_SAMPLES + 1), SAMPLE)?;
        }
        take(&mut f, len - EDGE, EDGE)
    };
    if read().is_err() {
        return format!("unreadable:{len}");
    }
    // 整檔雜湊時只看內容（重寫但內容相同不算變）；抽樣的大檔再加修改時間
    if len <= FULL_LIMIT {
        format!("{len}:{}", h.finish_hex())
    } else {
        format!("{len}:{}:{}", mtime_ns(md), h.finish_hex())
    }
}

fn dir_fp(root: &Path) -> String {
    let mut h = Sha256::new();
    let mut count = 0usize;
    let mut truncated = false;
    fn walk(dir: &Path, rel: &str, depth: usize, h: &mut Sha256, count: &mut usize, truncated: &mut bool) {
        if depth > MAX_DEPTH {
            *truncated = true;
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else {
            h.update(format!("{rel}/<unreadable>\n").as_bytes());
            return;
        };
        let mut names: Vec<_> = rd.flatten().collect();
        names.sort_by_key(|e| e.file_name());
        for e in names {
            if *count >= MAX_ENTRIES {
                *truncated = true;
                return;
            }
            *count += 1;
            let name = e.file_name().to_string_lossy().into_owned();
            let r = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            // 不跟著捷徑走（避免繞圈）
            let Ok(md) = std::fs::symlink_metadata(e.path()) else { continue };
            if md.is_dir() {
                h.update(format!("D {r}\n").as_bytes());
                walk(&e.path(), &r, depth + 1, h, count, truncated);
            } else if md.is_file() {
                h.update(format!("F {r} {}\n", file_fp(&e.path(), &md)).as_bytes());
            } else {
                h.update(format!("L {r}\n").as_bytes());
            }
        }
    }
    walk(root, "", 0, &mut h, &mut count, &mut truncated);
    if truncated {
        // 沒看完的資料夾不能斷定「沒變」：加上這次的時間，讓快取一定對不上
        let nonce = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return format!("dir:{count}+:{}:incomplete-{nonce}-{seq}", h.finish_hex());
    }
    format!("dir:{count}:{}", h.finish_hex())
}

/// 小的 JSON 陣列檔、內容全是字串＝路徑清單（多機位、多個來源）。
fn list_entries(p: &Path, md: &std::fs::Metadata) -> Option<Vec<String>> {
    if md.len() > 1024 * 1024 || p.extension().and_then(|e| e.to_str()) != Some("json") {
        return None;
    }
    let text = std::fs::read_to_string(p).ok()?;
    if !text.trim_start().starts_with('[') {
        return None;
    }
    serde_json::from_str::<Vec<String>>(&text).ok()
}

/// 任意路徑的指紋；相對路徑（清單裡的）以 `base` 為準。
pub fn fingerprint(p: &Path, base: &Path) -> String {
    fingerprint_depth(p, base, 0)
}

fn fingerprint_depth(p: &Path, base: &Path, depth: usize) -> String {
    let Ok(md) = std::fs::metadata(p) else { return "missing".into() };
    if md.is_dir() {
        return dir_fp(p);
    }
    let own = file_fp(p, &md);
    match (depth, list_entries(p, &md)) {
        (0, Some(list)) => {
            let mut h = Sha256::new();
            for item in &list {
                let ip = bm_core::plugin::resolve(base, item);
                h.update(format!("{item}={}\n", fingerprint_depth(&ip, base, 1)).as_bytes());
            }
            format!("list:{own}:{}", h.finish_hex())
        }
        _ => own,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bm-fp-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn file_inside_folder_changes_fingerprint() {
        let d = tmp("dir");
        std::fs::write(d.join("metadata.json"), "{}").unwrap();
        std::fs::write(d.join("detections.jsonl"), "{\"a\":1}\n").unwrap();
        let a = fingerprint(&d, &d);
        std::fs::write(d.join("detections.jsonl"), "{\"a\":2}\n").unwrap();
        let b = fingerprint(&d, &d);
        assert_ne!(a, b, "資料夾裡的檔案改了，指紋要變");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub").join("x.txt"), "1").unwrap();
        assert_ne!(b, fingerprint(&d, &d), "多了子資料夾的檔案也要變");
    }

    #[test]
    fn same_content_rewritten_is_same() {
        let d = tmp("same");
        let f = d.join("m.json");
        std::fs::write(&f, "{\"x\":1}").unwrap();
        let a = fingerprint(&f, &d);
        std::fs::write(&f, "{\"x\":1}").unwrap();
        assert_eq!(a, fingerprint(&f, &d));
    }

    #[test]
    fn large_file_middle_change_detected() {
        let d = tmp("big");
        let f = d.join("big.bin");
        let mut data = vec![7u8; 5 * 1024 * 1024];
        std::fs::write(&f, &data).unwrap();
        let a = fingerprint(&f, &d);
        // 抽樣點上的改變（同樣大小）
        let off = ((data.len() as u64 - SAMPLE) * 4 / 9) as usize + 10;
        data[off] = 8;
        std::fs::write(&f, &data).unwrap();
        assert_ne!(a, fingerprint(&f, &d));
    }

    /// 中型檔（例：幾百 MB 的骨架 JSONL）不在抽樣點上的改動，即使大小和修改時間都沒變也要發現。
    #[test]
    fn change_outside_samples_with_same_mtime_detected() {
        let d = tmp("mtime");
        let f = d.join("pose.jsonl");
        let mut data = vec![b'a'; 2 * 1024 * 1024];
        std::fs::write(&f, &data).unwrap();
        let t0 = std::fs::metadata(&f).unwrap().modified().unwrap();
        let a = fingerprint(&f, &d);
        data[300_000] = b'b'; // 舊做法：頭 256 KB 與第 2 個抽樣點（約 462 KB）之間，沒看到
        std::fs::write(&f, &data).unwrap();
        std::fs::File::options().write(true).open(&f).unwrap().set_modified(t0).unwrap();
        assert_ne!(a, fingerprint(&f, &d), "內容改了就要變，不能靠修改時間");
    }

    /// 資料夾太深（或太多項）沒有看完，就不能當成「沒變」：每次指紋都不同＝不沿用快取。
    #[test]
    fn truncated_folder_never_matches() {
        let d = tmp("deep");
        let mut p = d.clone();
        for i in 0..(MAX_DEPTH + 3) {
            p = p.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("x.txt"), "1").unwrap();
        assert_ne!(fingerprint(&d, &d), fingerprint(&d, &d), "沒看完的資料夾不能沿用快取");
    }

    #[test]
    fn list_file_follows_entries() {
        let d = tmp("list");
        std::fs::write(d.join("a.jsonl"), "1").unwrap();
        std::fs::write(d.join("b.jsonl"), "2").unwrap();
        let list = d.join("cams.json");
        std::fs::write(&list, "[\"a.jsonl\", \"b.jsonl\"]").unwrap();
        let x = fingerprint(&list, &d);
        std::fs::write(d.join("b.jsonl"), "3").unwrap();
        assert_ne!(x, fingerprint(&list, &d), "清單裡的檔案改了，清單的指紋要變");
    }
}
