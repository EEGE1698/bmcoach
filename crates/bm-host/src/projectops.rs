//! 專案：建立、讀取、改設定、示範資料。
//!
//! 只記錄使用者檔案的路徑，從不複製、搬移或修改使用者的檔案。

use crate::registry::Installed;
use crate::run;
use bm_core::court::Handedness;
use bm_core::files::IdentityFile;
use bm_core::plugin::{read_json, write_json_safe, Job, ResultStatus, PROTOCOL};
use bm_core::project::{ProjectFile, SourceRef, PROJECT_FILE};
use bm_core::signal::{kinds, SignalEntry, SignalIndex};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

pub const IDENTITY_FILE: &str = "identity.json";
/// 使用者在介面上手動點的球場角點（優先於自動偵測）
pub const MANUAL_COURT_FILE: &str = "manual_court.json";
/// 選的範本（從範本庫複製一份到專案裡）
pub const TEMPLATE_FILE: &str = "template.json";
pub const SOURCES_DIR: &str = "sources";
/// 「哪個是你」的候選清單（從感知資料整理；介面用）
pub const TRACKS_FILE: &str = "tracks.json";

/// 感知資料表頭的 `audio`（相對路徑以該檔所在資料夾為準）；檔案存在才回傳。
fn header_audio(perception: &Path) -> Option<std::path::PathBuf> {
    use std::io::BufRead;
    let f = std::fs::File::open(perception).ok()?;
    let mut first = String::new();
    std::io::BufReader::new(f).read_line(&mut first).ok()?;
    let line = first.strip_prefix('\u{feff}').unwrap_or(&first).trim();
    let bm_core::contract::Record::Header(h) = serde_json::from_str(line).ok()? else { return None };
    let p = bm_core::plugin::resolve(perception.parent()?, &h.audio?);
    p.is_file().then_some(p)
}

/// 檢查過、整理好的來源（還沒碰磁碟）。只能由 [`prepare`] 產生，所以拿到它就表示檢查都過了。
pub struct Prepared(Vec<SourceRef>);

pub fn create(dir: &Path, sources: Vec<SourceRef>, me: Option<u32>, hand: Handedness, name: Option<String>) -> Result<(), String> {
    if dir.join(PROJECT_FILE).exists() {
        return Err(format!("{} 已經是專案了；要重新分析請用 `bmcoach run`", dir.display()));
    }
    let prepared = prepare(sources)?;
    create_prepared(dir, prepared, me, hand, name)
}

/// 建專案前的所有檢查：來源存在、內容跟種類對得上、骨架配回原片、補上表頭記的聲音。
/// 不建任何資料夾，失敗時什麼都不留（建了才發現不對，會留下半個專案，而且我們不刪東西）。
/// 介面要先在專案資料夾區保留一個名字，所以先呼叫這個，過了才保留、才寫。
pub fn prepare(sources: Vec<SourceRef>) -> Result<Prepared, String> {
    if sources.is_empty() {
        return Err("至少要提供一個來源（感知資料、Good-Badminton 輸出、聲音或影片）".into());
    }
    let mut abs_sources = Vec::new();
    for s in sources {
        let p = Path::new(&s.path);
        let abs = p.canonicalize().map_err(|e| format!("找不到 {}：{e}", p.display()))?;
        let s = SourceRef { path: abs.to_string_lossy().into_owned(), ..s };
        validate_source(&s)?;
        abs_sources.push(s);
    }
    pair_skeletons(&mut abs_sources)?;
    // 沒有另外給聲音來源、感知資料的表頭有寫 audio：拿它來偵測擊球聲（以前只給多機位對時用，擊球事件只剩揮拍）
    if !abs_sources.iter().any(|s| s.kind == kinds::AUDIO_SOURCE) {
        let found = abs_sources.iter().filter(|s| s.kind == kinds::PERCEPTION_CONTRACT).find_map(|s| header_audio(Path::new(&s.path)));
        if let Some(a) = found.and_then(|a| a.canonicalize().ok()) {
            let s = SourceRef { kind: kinds::AUDIO_SOURCE.into(), path: a.to_string_lossy().into_owned(), note_zh: Some("取自感知資料表頭的 audio".into()) };
            if validate_source(&s).is_ok() {
                abs_sources.push(s);
            }
        }
    }
    Ok(Prepared(abs_sources))
}

/// 用檢查過的來源建專案（資料夾不存在就建；介面會先保留一個空的）。
pub fn create_prepared(dir: &Path, prepared: Prepared, me: Option<u32>, hand: Handedness, name: Option<String>) -> Result<(), String> {
    if dir.join(PROJECT_FILE).exists() {
        return Err(format!("{} 已經是專案了；要重新分析請用 `bmcoach run`", dir.display()));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("無法建立 {}：{e}", dir.display()))?;
    let mut pf = ProjectFile::new(prepared.0, me, hand);
    pf.name = name;
    write_json_safe(&dir.join(PROJECT_FILE), &pf)?;
    // 「哪個是你」的清單：命令列與介面建的專案都要有（以前只有介面建的才有）
    if let Some(t) = pf.sources.iter().map(|s| crate::inspect::inspect(&s.path)).find(|i| !i.tracks.is_empty()) {
        write_json_safe(&dir.join(TRACKS_FILE), &t.tracks)?;
    }
    if let Some(m) = me {
        write_json_safe(&dir.join(IDENTITY_FILE), &IdentityFile { me: m, handedness: hand })?;
    }
    // 先建一次索引，確認來源都合理
    base_index(dir, &pf)?;
    Ok(())
}

/// 在其他裝置（例如 Colab）轉好的骨架跟原片一起丟進來：每份骨架配回自己的原片
/// （規則見 `bm_core::contract::pair_with_videos`），照影片的順序排機位（第一支影片＝主機位），
/// 在來源上記下配到哪支、怎麼配的。配不起來就不建專案，不讓分析跑一半。
/// 只有骨架沒有影片時：單機位照跑（擊球只能靠揮拍）；多機位要靠擊球聲對時，每份都要找得到自己的原片。
fn pair_skeletons(sources: &mut [SourceRef]) -> Result<(), String> {
    use bm_core::contract::{header_media, pair_with_videos, read_header, VideoFile};
    let of_kind = |k: &str| sources.iter().enumerate().filter(|(_, s)| s.kind == k).map(|(i, _)| i).collect::<Vec<_>>();
    let (sk, vids) = (of_kind(kinds::PERCEPTION_CONTRACT), of_kind(kinds::VIDEO));
    if sk.is_empty() {
        return Ok(());
    }
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let skels = sk
        .iter()
        .map(|&i| {
            let p = std::path::PathBuf::from(&sources[i].path);
            read_header(&p).map(|h| (h, p))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if vids.is_empty() {
        if skels.len() >= 2 {
            if let Some((_, p)) = skels.iter().find(|(h, p)| header_media(h, p).is_none()) {
                return Err(format!("多機位要靠擊球聲對時，可是「{}」找不到它的原片。請把原片跟骨架一起丟進來", name(p)));
            }
        }
        return Ok(());
    }
    let videos: Vec<VideoFile> = vids.iter().map(|&i| VideoFile::probe(Path::new(&sources[i].path))).collect();
    let pairs = pair_with_videos(&skels, &videos)?;
    let mut ordered: Vec<(usize, SourceRef)> = pairs
        .iter()
        .zip(&sk)
        .map(|(&(vi, by), &i)| {
            let note = format!("對應影片「{}」（{}）", name(&videos[vi].path), by.zh());
            (vi, SourceRef { note_zh: Some(note), ..sources[i].clone() })
        })
        .collect();
    ordered.sort_by_key(|(vi, _)| *vi);
    for (&slot, (_, s)) in sk.iter().zip(ordered) {
        sources[slot] = s;
    }
    Ok(())
}

/// 一個來源的內容跟它的種類對得上（例：不是每個 .jsonl 都是骨架資料、檔案不是空的）。
pub fn validate_source(s: &SourceRef) -> Result<(), String> {
    let p = Path::new(&s.path);
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| s.path.clone());
    let md = std::fs::metadata(p).map_err(|e| format!("找不到「{name}」：{e}"))?;
    if md.is_file() && md.len() == 0 {
        return Err(format!("「{name}」是空的檔案"));
    }
    let (kind, label) = crate::inspect::kind_of(p);
    match kind {
        Some(k) if k == s.kind => Ok(()),
        // 影片裡的聲音：同一個檔案當聲音來源
        Some(k) if k == kinds::VIDEO && s.kind == kinds::AUDIO_SOURCE => Ok(()),
        Some(_) => Err(format!("「{name}」看起來是{label}，不是「{}」", s.kind)),
        None => Err(format!("認不出「{name}」（{label}）")),
    }
}

pub fn load(dir: &Path) -> Result<ProjectFile, String> {
    read_json(&dir.join(PROJECT_FILE)).map_err(|e| format!("{e}\n（{} 不是專案資料夾？先用 `bmcoach new` 建立）", dir.display()))
}

/// 改「哪個是你」與持拍手；下次分析生效。
/// 改「哪個是你」、球場角點、範本之前先確認這個專案沒有正在跑的分析（介面、命令列、另一個主程式都算）：
/// 分析跑到一半時外掛是各自開始時才讀這些檔，改了會讓同一次分析前半用舊的、後半用新的（把別人當成你）。
pub const BUSY_ZH: &str = "分析正在進行中";
pub fn ensure_not_running(dir: &Path) -> Result<(), String> {
    run::lock_project(dir).map(drop).map_err(|_| format!("{BUSY_ZH}，等這次跑完（或按取消）再改；不然同一次分析會混用新舊設定"))
}

pub fn set_identity(dir: &Path, me: Option<u32>, hand: Handedness) -> Result<(), String> {
    ensure_not_running(dir)?;
    let mut pf = load(dir)?;
    pf.me = me;
    pf.handedness = hand;
    write_json_safe(&dir.join(PROJECT_FILE), &pf)?;
    if let Some(m) = me {
        write_json_safe(&dir.join(IDENTITY_FILE), &IdentityFile { me: m, handedness: hand })?;
    }
    Ok(())
}

/// 改顯示名稱（只改介面上的名字；資料夾不動）。
pub fn set_name(dir: &Path, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("名稱不能是空的".into());
    }
    if name.chars().count() > 80 {
        return Err("名稱太長（最多 80 個字）".into());
    }
    ensure_not_running(dir)?;
    let mut pf = load(dir)?;
    pf.name = Some(name.to_string());
    write_json_safe(&dir.join(PROJECT_FILE), &pf)
}

/// 封存或取消封存：只是從首頁清單收起來，什麼都不刪。
pub fn set_archived(dir: &Path, archived: bool) -> Result<(), String> {
    ensure_not_running(dir)?;
    let mut pf = load(dir)?;
    pf.archived = archived;
    write_json_safe(&dir.join(PROJECT_FILE), &pf)
}

/// 每次分析的起點：只有使用者提供的來源與身分。
///
/// 同一種來源有多個時（例如多支機位的影片），寫一份清單檔，數量記在 `n`；
/// 聲音只取一個：另外給的聲音檔優先（舊版專案可能把「取自影片的聲音」排在它前面），
/// 都是影片聲音就用第一個（主機位），其他機位的聲音由多機位外掛處理。
pub fn base_index(dir: &Path, pf: &ProjectFile) -> Result<SignalIndex, String> {
    let mut idx = SignalIndex::default();
    let mut by_kind: BTreeMap<&str, Vec<&SourceRef>> = BTreeMap::new();
    for s in &pf.sources {
        by_kind.entry(s.kind.as_str()).or_default().push(s);
    }
    let videos: Vec<&str> = pf.sources.iter().filter(|s| s.kind == kinds::VIDEO).map(|s| s.path.as_str()).collect();
    for (kind, mut list) in by_kind {
        if kind == kinds::AUDIO_SOURCE {
            if let Some(i) = list.iter().position(|s| !videos.contains(&s.path.as_str())) {
                list.swap(0, i);
            }
        }
        let (file, n) = if list.len() == 1 || kind == kinds::AUDIO_SOURCE {
            (list[0].path.clone(), list.len() as u64)
        } else {
            let sdir = dir.join(SOURCES_DIR);
            std::fs::create_dir_all(&sdir).map_err(|e| format!("無法建立 {}：{e}", sdir.display()))?;
            let rel = format!("{SOURCES_DIR}/{kind}.json");
            let paths: Vec<&str> = list.iter().map(|s| s.path.as_str()).collect();
            write_json_safe(&dir.join(&rel), &paths)?;
            (rel, list.len() as u64)
        };
        idx.set(SignalEntry { kind: kind.into(), file, quality: 1.0, coverage: 1.0, n, producer: "user".into(), note_zh: list[0].note_zh.clone(), deps: Vec::new() });
    }
    if dir.join(MANUAL_COURT_FILE).is_file() && !pf.manual_court_off {
        idx.set(SignalEntry {
            kind: kinds::COURT_CORNERS.into(),
            file: MANUAL_COURT_FILE.into(),
            quality: 1.0,
            coverage: 1.0,
            n: 4,
            producer: "user".into(),
            note_zh: Some("手動點的球場角點".into()),
            deps: Vec::new(),
        });
    }
    if pf.template.is_some() && dir.join(TEMPLATE_FILE).is_file() {
        idx.set(SignalEntry {
            kind: kinds::TEMPLATES.into(),
            file: TEMPLATE_FILE.into(),
            quality: 1.0,
            coverage: 1.0,
            n: 1,
            producer: "user".into(),
            note_zh: pf.template.clone(),
            deps: Vec::new(),
        });
    }
    if let Some(m) = pf.me {
        if !dir.join(IDENTITY_FILE).is_file() {
            write_json_safe(&dir.join(IDENTITY_FILE), &IdentityFile { me: m, handedness: pf.handedness })?;
        }
        idx.set(SignalEntry {
            kind: kinds::IDENTITY.into(),
            file: IDENTITY_FILE.into(),
            quality: 1.0,
            coverage: 1.0,
            n: 1,
            producer: "user".into(),
            note_zh: Some(format!("使用者指定：編號 {m} 是我")),
            deps: Vec::new(),
        });
    }
    Ok(idx)
}

/// 用示範資料產生器建立一個專案（資料放在專案裡的 demo-data/）。
/// `full`：雙機位、120 fps、球、球拍、上手揮拍與跨步落地（可以跑 3D 相關的全部分析）。
pub fn make_demo_with(project: &Path, synth: &Installed, cancel: Option<&AtomicBool>, full: bool) -> Result<(), String> {
    let launch = synth.launch().ok_or("示範資料產生器缺執行檔")?;
    let data = project.join("demo-data");
    std::fs::create_dir_all(&data).map_err(|e| format!("無法建立 {}：{e}", data.display()))?;
    let data = data.canonicalize().map_err(|e| e.to_string())?;
    let job = Job {
        protocol: PROTOCOL,
        plugin: synth.manifest.id.clone(),
        project_dir: project.canonicalize().map_err(|e| e.to_string())?.to_string_lossy().into_owned(),
        out_dir: data.to_string_lossy().into_owned(),
        inputs: BTreeMap::new(),
        params: if full { serde_json::json!({ "seed": 7, "scenario": "full" }) } else { serde_json::json!({ "seed": 1 }) },
    };
    let (res, _) = run::run_job(&launch, &data, &job, cancel, None)?;
    if res.status != ResultStatus::Ok {
        return Err(res.error_zh.unwrap_or_else(|| "示範資料產生失敗".into()));
    }
    if full {
        let mut sources = Vec::new();
        for (i, p) in res.produced.iter().filter(|p| p.kind == "demo_perception").enumerate() {
            sources.push(SourceRef { kind: kinds::PERCEPTION_CONTRACT.into(), path: data.join(&p.file).to_string_lossy().into_owned(), note_zh: Some(format!("合成感知資料（機位 {}）", i + 1)) });
        }
        for (i, p) in res.produced.iter().filter(|p| p.kind == "demo_audio").enumerate() {
            sources.push(SourceRef { kind: kinds::AUDIO_SOURCE.into(), path: data.join(&p.file).to_string_lossy().into_owned(), note_zh: Some(format!("合成擊球聲（機位 {}）", i + 1)) });
        }
        return create(project, sources, Some(1), Handedness::Right, Some("完整示範：雙機位 3D、20 次接球".into()));
    }
    let file_of = |kind: &str| -> Result<String, String> {
        res.produced.iter().find(|p| p.kind == kind).map(|p| data.join(&p.file).to_string_lossy().into_owned()).ok_or(format!("示範資料缺 {kind}"))
    };
    let sources = vec![
        SourceRef { kind: kinds::PERCEPTION_CONTRACT.into(), path: file_of("demo_perception")?, note_zh: Some("合成感知資料".into()) },
        SourceRef { kind: kinds::AUDIO_SOURCE.into(), path: file_of("demo_audio")?, note_zh: Some("合成擊球聲".into()) },
    ];
    create(project, sources, Some(1), Handedness::Right, Some("示範：合成單打 16 次接球".into()))
}

/// 開始前勾選：這次要跑哪些分析（外掛編號）；None＝全部。需要的前置步驟執行時會自動帶入。
/// 「哪個是你」的清單：從感知資料整理（使用者給的，或「影片轉骨架」剛產生的）。
/// 從影片建的專案，建立時還沒有骨架，清單要等第一次分析跑完才補得出來。
/// 多機位時感知資料是一份路徑清單，用第一支（主機位）的。
pub fn refresh_tracks(dir: &Path, idx: &SignalIndex) -> Result<bool, String> {
    let Some(e) = idx.get(kinds::PERCEPTION_CONTRACT) else { return Ok(false) };
    let mut path = bm_core::plugin::resolve(dir, &e.file);
    if path.extension().is_some_and(|x| x == "json") {
        if let Ok(list) = read_json::<Vec<String>>(&path) {
            match list.first() {
                Some(first) => path = bm_core::plugin::resolve(dir, first),
                None => return Ok(false),
            }
        }
    }
    let t = crate::inspect::inspect(&path.to_string_lossy());
    if t.tracks.is_empty() {
        return Ok(false);
    }
    write_json_safe(&dir.join(TRACKS_FILE), &t.tracks)?;
    Ok(true)
}

pub fn set_selection(dir: &Path, selected: Option<Vec<String>>) -> Result<(), String> {
    let mut pf = load(dir)?;
    if let Some(s) = &selected {
        if s.iter().any(|id| bm_core::catalog::check_id_version(id, "0").is_err()) {
            return Err("勾選清單裡有不合理的編號".into());
        }
        if s.is_empty() {
            return Err("至少要勾一項分析".into());
        }
        // 只收真的能跑的分析功能（工具、規劃中、沒安裝的都不行）：不然存進去之後，真正的分析全被當成「這次沒選」，整輪什麼都不跑
        let reg = crate::registry::discover();
        let ok = |id: &str| reg.analysis().any(|p| p.manifest.id == id && p.entry.is_some() && p.manifest.status != bm_core::plugin::PluginStatus::Planned);
        if let Some(bad) = s.iter().find(|id| !ok(id)) {
            return Err(format!("「{bad}」不是可以勾選的分析功能（沒有安裝、還在規劃中、或是工具）"));
        }
    }
    pf.selected = selected;
    write_json_safe(&dir.join(PROJECT_FILE), &pf)
}

/// 手動點球場四個角（順序：近左、近右、遠右、遠左，畫面像素）；None＝先不用手動的（檔案保留）。
pub fn set_manual_court(dir: &Path, corners: Option<[[f64; 2]; 4]>) -> Result<(), String> {
    ensure_not_running(dir)?;
    let mut pf = load(dir)?;
    match corners {
        Some(c) => {
            // 四邊形要夠大、不能交叉、左右不能反（點錯順序常見）
            if let Some(why) = bm_core::court::corner_order_problem(&c) {
                return Err(why);
            }
            let file = bm_core::files::CourtCornersFile { corners_px: c, extra: BTreeMap::new(), conf: Some(1.0), source: Some("manual".into()) };
            write_json_safe(&dir.join(MANUAL_COURT_FILE), &file)?;
            pf.manual_court_off = false;
        }
        None => pf.manual_court_off = true,
    }
    write_json_safe(&dir.join(PROJECT_FILE), &pf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bm-projops-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 16-bit 單聲道 WAV（0.1 秒靜音）
    fn tiny_wav(p: &Path) {
        let n = 1600u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + n * 2).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&16000u32.to_le_bytes());
        b.extend_from_slice(&32000u32.to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(n * 2).to_le_bytes());
        b.extend(std::iter::repeat_n(0u8, (n * 2) as usize));
        std::fs::write(p, b).unwrap();
    }

    /// 另外給的聲音檔優先於「取自影片的聲音」，不管排在前面還是後面。
    #[test]
    fn an_explicit_audio_file_wins_over_the_video_soundtrack() {
        let d = tmp("audio-pick");
        let src = |kind: &str, path: &str, note: Option<&str>| SourceRef { kind: kind.into(), path: path.into(), note_zh: note.map(Into::into) };
        // 舊版伺服器的排法：影片 → 取自影片的聲音 → 使用者另外給的 WAV
        let pf = ProjectFile::new(
            vec![src(kinds::VIDEO, "/v/a.mp4", None), src(kinds::AUDIO_SOURCE, "/v/a.mp4", Some("取自影片的聲音")), src(kinds::AUDIO_SOURCE, "/v/court.wav", None)],
            None,
            Handedness::Right,
        );
        let idx = base_index(&d, &pf).unwrap();
        assert_eq!(idx.get(kinds::AUDIO_SOURCE).map(|e| e.file.as_str()), Some("/v/court.wav"));
        // 只有影片聲音：照舊用它
        let pf = ProjectFile::new(vec![src(kinds::VIDEO, "/v/a.mp4", None), src(kinds::AUDIO_SOURCE, "/v/a.mp4", Some("取自影片的聲音"))], None, Handedness::Right);
        assert_eq!(base_index(&d, &pf).unwrap().get(kinds::AUDIO_SOURCE).map(|e| e.file.as_str()), Some("/v/a.mp4"));
    }

    /// Colab 轉好的骨架：表頭只有檔名和影片身分，聲音路徑在這台電腦上不存在。
    fn colab_skeleton(dir: &Path, file: &str, video: &Path) -> std::path::PathBuf {
        let id = bm_core::contract::video_id(video).unwrap();
        let size = std::fs::metadata(video).unwrap().len();
        let name = video.file_name().unwrap().to_string_lossy();
        let header = format!(
            r#"{{"type":"header","schema":"bmcoach.perception/0.1","camera_id":0,"video":{{"path":"{name}","width":1280,"height":720,"fps":30,"name":"{name}","size_bytes":{size},"id":"{id}"}},"skeleton":"blazepose33","audio":"{name}","has_end_record":true}}"#
        );
        let body = format!("{header}\n{}\n{}\n", r#"{"type":"frame","t_us":0,"persons":[{"track":5,"bbox":[600,400,80,200]}]}"#, r#"{"type":"end","frames":1}"#);
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(file);
        std::fs::write(&p, body).unwrap();
        p
    }

    fn fake_video(dir: &Path, name: &str, seed: u8) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, vec![seed; 3000]).unwrap();
        p
    }

    fn src(kind: &str, p: &Path) -> SourceRef {
        SourceRef { kind: kind.into(), path: p.to_string_lossy().into_owned(), note_zh: None }
    }

    /// 改名只改顯示名稱、封存只是收起來：資料夾、來源、結果都不動。
    #[test]
    fn rename_and_archive_only_touch_the_project_file() {
        let d = tmp("rename");
        let v = fake_video(&d.join("videos"), "a.mp4", 1);
        let proj = d.join("p");
        create(&proj, vec![src(kinds::VIDEO, &v)], None, Handedness::Right, Some("舊名".into())).unwrap();
        let sources_before = load(&proj).unwrap().sources;
        set_name(&proj, "  週六雙打  ").unwrap();
        assert_eq!(load(&proj).unwrap().name.as_deref(), Some("週六雙打"));
        assert!(set_name(&proj, "   ").is_err(), "空白名稱不收");
        assert!(set_name(&proj, &"長".repeat(81)).is_err());
        set_archived(&proj, true).unwrap();
        let pf = load(&proj).unwrap();
        assert!(pf.archived);
        assert_eq!(pf.sources, sources_before);
        assert!(v.is_file() && proj.is_dir());
        set_archived(&proj, false).unwrap();
        let text = std::fs::read_to_string(proj.join(PROJECT_FILE)).unwrap();
        assert!(!text.contains("archived"), "沒封存就不寫這個欄位（舊版讀得懂）：{text}");
    }

    /// 骨架跟原片一起丟進來、順序跟影片相反：照影片身分配對，照影片的順序排機位，使用者的檔案不動。
    #[test]
    fn colab_skeletons_are_paired_with_their_videos_and_ordered_like_them() {
        let d = tmp("pair");
        let (va, vb) = (fake_video(&d.join("videos"), "a.mp4", 1), fake_video(&d.join("videos"), "b.mp4", 2));
        let sb = colab_skeleton(&d.join("colab"), "b.perception.jsonl", &vb);
        let sa = colab_skeleton(&d.join("colab"), "a.perception.jsonl", &va);
        let before = std::fs::read(&sa).unwrap();
        let proj = d.join("p");
        let sources = vec![src(kinds::VIDEO, &va), src(kinds::VIDEO, &vb), src(kinds::PERCEPTION_CONTRACT, &sb), src(kinds::PERCEPTION_CONTRACT, &sa)];
        create(&proj, sources, None, Handedness::Right, None).unwrap();
        let pf = load(&proj).unwrap();
        let sk: Vec<&SourceRef> = pf.sources.iter().filter(|s| s.kind == kinds::PERCEPTION_CONTRACT).collect();
        assert!(sk[0].path.ends_with("a.perception.jsonl") && sk[1].path.ends_with("b.perception.jsonl"), "第一支影片的骨架要排第一（主機位）：{sk:?}");
        let note = sk[0].note_zh.as_deref().unwrap_or("");
        assert!(note.contains("a.mp4") && note.contains("影片身分"), "{note}");
        assert_eq!(std::fs::read(&sa).unwrap(), before, "使用者的骨架檔不能被改");
    }

    /// 影片比骨架多：不建專案（建了只會跑一半），而且資料夾都不留。
    #[test]
    fn a_video_without_its_skeleton_is_refused_before_anything_is_created() {
        let d = tmp("pair-missing");
        let (va, vb) = (fake_video(&d, "a.mp4", 1), fake_video(&d, "b.mp4", 2));
        let sa = colab_skeleton(&d.join("colab"), "a.perception.jsonl", &va);
        let proj = d.join("p");
        let e = create(&proj, vec![src(kinds::VIDEO, &va), src(kinds::VIDEO, &vb), src(kinds::PERCEPTION_CONTRACT, &sa)], None, Handedness::Right, None).unwrap_err();
        assert!(e.contains("有影片沒有對應的骨架"), "{e}");
        assert!(!proj.exists(), "被拒絕時不能留下半個專案");
    }

    /// 只有骨架：單機位照建；多機位要靠聲音對時，找不到原片就說清楚。
    #[test]
    fn skeletons_without_videos_work_for_one_camera_but_not_for_several() {
        let d = tmp("pair-novideo");
        let (va, vb) = (fake_video(&d.join("elsewhere"), "a.mp4", 1), fake_video(&d.join("elsewhere"), "b.mp4", 2));
        let sa = colab_skeleton(&d.join("colab"), "a.perception.jsonl", &va);
        let sb = colab_skeleton(&d.join("colab"), "b.perception.jsonl", &vb);
        create(&d.join("one"), vec![src(kinds::PERCEPTION_CONTRACT, &sa)], None, Handedness::Right, None).unwrap();
        let e = create(&d.join("two"), vec![src(kinds::PERCEPTION_CONTRACT, &sa), src(kinds::PERCEPTION_CONTRACT, &sb)], None, Handedness::Right, None).unwrap_err();
        assert!(e.contains("多機位要靠擊球聲對時"), "{e}");
    }

    /// 命令列建的專案也要有「哪個是你」清單；表頭寫的 audio 要拿來偵測擊球聲。
    #[test]
    fn cli_project_gets_track_list_and_header_audio() {
        let d = tmp("cli");
        tiny_wav(&d.join("cam1.wav"));
        let header = r#"{"type":"header","schema":"bmcoach.perception/0.1","camera_id":0,"video":{"path":"cam1.mp4","width":1280,"height":720,"fps":30},"skeleton":"coco17","audio":"cam1.wav"}"#;
        let frame = |t: i64| format!(r#"{{"type":"frame","t_us":{t},"persons":[{{"track":5,"bbox":[600,400,80,200]}},{{"track":8,"bbox":[640,100,40,100]}}]}}"#);
        let body = format!("{}{header}\n{}\n{}\n{}\n", '\u{feff}', frame(0), frame(33_333), r#"{"type":"tracks","map":{"5":1,"8":2}}"#);
        let jsonl = d.join("cam1.perception.jsonl");
        std::fs::write(&jsonl, body).unwrap();
        let proj = d.join("p");
        let src = SourceRef { kind: kinds::PERCEPTION_CONTRACT.into(), path: jsonl.to_string_lossy().into_owned(), note_zh: None };
        create(&proj, vec![src], None, Handedness::Right, None).unwrap();
        let pf = load(&proj).unwrap();
        assert!(pf.sources.iter().any(|s| s.kind == kinds::AUDIO_SOURCE && s.path.ends_with("cam1.wav")), "{:?}", pf.sources);
        let t: serde_json::Value = bm_core::plugin::read_json(&proj.join(TRACKS_FILE)).expect("要有 tracks.json");
        assert_eq!(t.as_array().map(Vec::len), Some(2), "{t}");
    }
}
