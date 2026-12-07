//! 判斷丟進來的檔案是什麼（感知資料、Good-Badminton 輸出、影片、聲音），
//! 以及畫面裡有哪些人（讓使用者點「哪個是你」）。只讀不寫。

use bm_core::contract::{Record, TracksRec};
use bm_core::signal::kinds;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;

const VIDEO_EXT: [&str; 8] = ["mp4", "mov", "m4v", "mkv", "avi", "webm", "mts", "wmv"];
const AUDIO_EXT: [&str; 6] = ["wav", "mp3", "m4a", "aac", "flac", "ogg"];
const MAX_FRAMES: usize = 20_000;

#[derive(Debug, Clone, Serialize)]
pub struct TrackInfo {
    pub id: u32,
    pub frames: u64,
    pub side: &'static str,
    pub label_zh: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Inspected {
    pub path: String,
    pub name: String,
    pub is_dir: bool,
    /// 來源種類；認不出來時為 None
    pub kind: Option<&'static str>,
    pub label_zh: String,
    pub note_zh: Option<String>,
    pub size: u64,
    pub tracks: Vec<TrackInfo>,
}

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

pub fn kind_of(p: &Path) -> (Option<&'static str>, &'static str) {
    if p.is_dir() {
        if p.join("metadata.json").is_file() && p.join("detections.jsonl").is_file() {
            return (Some(kinds::GB_OUTPUT), "Good-Badminton 輸出");
        }
        return (None, "資料夾");
    }
    let e = ext(p);
    if VIDEO_EXT.contains(&e.as_str()) {
        return (Some(kinds::VIDEO), "影片");
    }
    if AUDIO_EXT.contains(&e.as_str()) {
        return (Some(kinds::AUDIO_SOURCE), "聲音");
    }
    if e == "jsonl" || e == "json" {
        if let Ok(f) = std::fs::File::open(p) {
            let mut first = String::new();
            let _ = BufReader::new(f).take_line(&mut first);
            // 第一行要是表頭、版本完全認得（不是含有某個字串就算）
            if first.contains("bmcoach.perception") {
                // 開頭的 UTF-8 BOM（記事本另存）匯入時會去掉，這裡也一樣
                let first = first.strip_prefix('\u{feff}').unwrap_or(&first);
                return match serde_json::from_str::<Record>(first.trim()) {
                    Ok(Record::Header(h)) if bm_core::contract::check_schema(&h.schema).is_ok() => (Some(kinds::PERCEPTION_CONTRACT), "骨架資料（感知資料）"),
                    Ok(Record::Header(_)) => (None, "不支援版本的感知資料"),
                    _ => (None, "格式錯誤的感知資料"),
                };
            }
        }
    }
    (None, "認不出來的檔案")
}

trait TakeLine {
    fn take_line(self, s: &mut String) -> std::io::Result<usize>;
}

impl<R: std::io::Read> TakeLine for BufReader<R> {
    fn take_line(mut self, s: &mut String) -> std::io::Result<usize> {
        let mut buf = Vec::new();
        let n = std::io::Read::take(&mut self, 64 * 1024).read_until(b'\n', &mut buf)?;
        *s = String::from_utf8_lossy(&buf).into_owned();
        Ok(n)
    }
}

/// 檔尾的「片段 → 球員編號」對照（感知外掛看完整支影片才寫，所以在最後）。
fn tail_tracks(p: &Path) -> Option<TracksRec> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(512 * 1024))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.lines().rev().filter(|l| l.contains("\"tracks\"")).find_map(|l| match serde_json::from_str::<Record>(l.trim()) {
        Ok(Record::Tracks(t)) => Some(t),
        _ => None,
    })
}

/// 感知資料裡的人：依平均位置判斷近端（畫面下方）或遠端。
fn perception_tracks(p: &Path) -> Result<Vec<TrackInfo>, String> {
    let map = tail_tracks(p);
    let f = std::fs::File::open(p).map_err(|e| e.to_string())?;
    let mut acc: BTreeMap<u32, (u64, f64, f64)> = BTreeMap::new();
    let mut frames = 0usize;
    for line in BufReader::new(f).lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() || !line.contains("\"frame\"") {
            continue;
        }
        let Ok(Record::Frame(fr)) = serde_json::from_str::<Record>(&line) else { continue };
        for person in fr.persons {
            // 位置：人框中心 → 關鍵點平均 → 具名關節平均（只有部分關節的資料也算）
            let center = |pts: Vec<[f64; 3]>| -> Option<(f64, f64)> {
                let pts: Vec<[f64; 3]> = pts.into_iter().filter(|q| q[2] > 0.3 && q[0].is_finite() && q[1].is_finite()).collect();
                if pts.is_empty() {
                    return None;
                }
                let n = pts.len() as f64;
                Some((pts.iter().map(|q| q[0]).sum::<f64>() / n, pts.iter().map(|q| q[1]).sum::<f64>() / n))
            };
            let c = match (&person.bbox, &person.kpts, &person.named) {
                (Some(b), _, _) => Some((b[0] + b[2] / 2.0, b[1] + b[3] / 2.0)),
                (None, Some(k), _) => center(k.clone()),
                (None, None, Some(nm)) => center(nm.values().copied().collect()),
                _ => None,
            };
            let Some((cx, cy)) = c else { continue };
            let id = match &map {
                Some(m) => match m.get(person.track) {
                    Some(id) => id,
                    None => continue,
                },
                None => person.track,
            };
            let e = acc.entry(id).or_insert((0, 0.0, 0.0));
            e.0 += 1;
            e.1 += cx;
            e.2 += cy;
        }
        frames += 1;
        if frames >= MAX_FRAMES {
            break;
        }
    }
    // 出現太少的（路人、誤判）不列
    let max = acc.values().map(|v| v.0).max().unwrap_or(0);
    let mut list: Vec<(u32, u64, f64, f64)> =
        acc.into_iter().filter(|(_, v)| v.0 * 5 >= max).map(|(id, v)| (id, v.0, v.1 / v.0 as f64, v.2 / v.0 as f64)).collect();
    list.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
    let half = list.len().div_ceil(2);
    let n_near = half;
    let mut out = Vec::new();
    for (i, (id, n, cx, _)) in list.iter().enumerate() {
        let near = i < n_near;
        let side = if near { "near" } else { "far" };
        let group: Vec<f64> = list.iter().enumerate().filter(|(j, _)| (*j < n_near) == near).map(|(_, t)| t.2).collect();
        let lr = if group.len() > 1 {
            let mid = group.iter().sum::<f64>() / group.len() as f64;
            if *cx < mid {
                "・左"
            } else {
                "・右"
            }
        } else {
            ""
        };
        let label = format!("{}{}（編號 {id}）", if near { "近端，靠鏡頭" } else { "遠端" }, lr);
        out.push(TrackInfo { id: *id, frames: *n, side, label_zh: label });
    }
    Ok(out)
}

pub fn inspect(path: &str) -> Inspected {
    let p = Path::new(path);
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string());
    let is_dir = p.is_dir();
    let size = std::fs::metadata(p).map(|m| if m.is_dir() { 0 } else { m.len() }).unwrap_or(0);
    let (kind, label) = kind_of(p);
    let mut note = None;
    let mut tracks = Vec::new();
    match kind {
        Some(k) if k == kinds::PERCEPTION_CONTRACT => match perception_tracks(p) {
            Ok(t) => tracks = t,
            Err(e) => note = Some(format!("讀取時出錯：{e}")),
        },
        Some(k) if k == kinds::GB_OUTPUT => {
            tracks = vec![
                TrackInfo { id: 1, frames: 0, side: "near", label_zh: "下半場，近端（編號 1）".into() },
                TrackInfo { id: 2, frames: 0, side: "far", label_zh: "上半場，遠端（編號 2）".into() },
            ];
            note = Some("Good-Badminton 只輸出雙手與重心，步法分析需要全身骨架".into());
        }
        Some(k) if k == kinds::VIDEO => {
            note = Some("影片要先經過「全身姿態＋球追蹤」外掛轉成骨架（規劃中）；目前會先取用影片的聲音".into());
        }
        None if !p.exists() => note = Some("找不到這個檔案".into()),
        _ => {}
    }
    Inspected { path: path.to_string(), name, is_dir, kind, label_zh: label.to_string(), note_zh: note, size, tracks }
}

#[derive(Debug, Clone, Serialize)]
pub struct DirEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    /// 看起來能用的來源種類
    pub kind: Option<&'static str>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DirListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<DirEntry>,
    pub roots: Vec<String>,
}

pub fn roots() -> Vec<String> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for c in b'C'..=b'Z' {
            let d = format!("{}:\\", c as char);
            if Path::new(&d).exists() {
                v.push(d);
            }
        }
    } else {
        v.push("/".into());
    }
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        v.insert(0, h.to_string_lossy().into_owned());
    }
    v
}

pub fn list_dir(path: &str) -> Result<DirListing, String> {
    let p = Path::new(path);
    let rd = std::fs::read_dir(p).map_err(|e| format!("打不開 {path}：{e}"))?;
    let mut entries: Vec<DirEntry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = e.path();
            let md = std::fs::metadata(&path).ok()?;
            let is_dir = md.is_dir();
            // 跟「檢查檔案」用同一套判斷：.json／.jsonl 要看第一行才算數（不是每個 .jsonl 都是骨架資料）
            let kind = kind_of(&path).0;
            Some(DirEntry { name, path: path.to_string_lossy().into_owned(), is_dir, size: if is_dir { 0 } else { md.len() }, kind })
        })
        .collect();
    entries.sort_by(|a, b| (!a.is_dir, a.name.to_lowercase()).cmp(&(!b.is_dir, b.name.to_lowercase())));
    let parent = p.parent().map(|q| q.to_string_lossy().into_owned()).filter(|s| !s.is_empty());
    Ok(DirListing { path: p.to_string_lossy().into_owned(), parent, entries, roots: roots() })
}
