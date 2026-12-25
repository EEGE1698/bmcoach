//! 外掛：匯入感知資料。
//!
//! 兩種來源：
//! - 感知合約 `bmcoach.perception/0.1`（JSONL）：完整骨架、球場、球、標註
//! - Good-Badminton 輸出資料夾：它的 detections.jsonl 每幀只有球員重心、雙手、球，
//!   沒有腳踝；每個半場只留一人。所以只能產生 wrists2d，不產生 pose2d，步法類外掛會被擋下並說明原因。

use bm_core::contract::{check_schema, scan_jsonl, CourtRec, Header, LabelRec, Outcome, Peek, PersonRec, Record, TracksRec};
use bm_core::files::{CamEntry, CourtCornersFile, MulticamFile, OutcomesFile, Racket2dFile, RacketFrame, Shuttle2dFile, VideoMetaFile};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::posestore::{PoseStore, TrackData};
use bm_core::signal::kinds;
use bm_core::skeleton::{Joint, Layout, ALL_JOINTS, LOWER_BODY};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

const CONF: f64 = 0.3;

/// 格式錯誤時附上正確寫法（JSON 解析的原文訊息看不出該怎麼改）。
fn format_hint(kind: &str) -> &'static str {
    match kind {
        "tracks" => "。tracks 行的寫法：{\"type\":\"tracks\",\"map\":{\"原始追蹤編號\":球員編號}}，例 {\"type\":\"tracks\",\"map\":{\"5\":1,\"8\":2}}（整條追蹤對應一位球員，不分時間）",
        "header" => "。表頭的 audio 要填聲音檔路徑字串，例 \"audio\":\"cam1.wav\"（只給多機位對時用；要偵測擊球聲請另外加聲音來源）",
        _ => "",
    }
}

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    if let Some(p) = job.input_path(kinds::PERCEPTION_CONTRACT) {
        // 多支機位時是一份路徑清單（JSON 陣列）
        let is_list = p.extension().is_some_and(|e| e == "json") && std::fs::read_to_string(&p).map(|s| s.trim_start().starts_with('[')).unwrap_or(false);
        if is_list {
            let paths: Vec<String> = read_json(&p)?;
            return import_multi(job, &paths);
        }
        let c = parse_contract(Path::new(&p))?;
        return finish(job, c);
    }
    if let Some(p) = job.input_path(kinds::GB_OUTPUT) {
        return import_gb(job, &p);
    }
    Err("沒有可匯入的來源：需要感知資料 JSONL 或 Good-Badminton 輸出資料夾".into())
}

struct Collected {
    store: PoseStore,
    court: Option<CourtCornersFile>,
    shuttle: Shuttle2dFile,
    labels: Vec<LabelRec>,
    source: String,
    notes: Vec<String>,
    racket: Racket2dFile,
}

/// 這個專案的原片（選用輸入；多支時是一份路徑清單）。
fn local_videos(job: &Job) -> Vec<bm_core::contract::VideoFile> {
    let Some(p) = job.input_path(kinds::VIDEO) else { return Vec::new() };
    let is_list = p.extension().is_some_and(|e| e == "json") && std::fs::read_to_string(&p).map(|s| s.trim_start().starts_with('[')).unwrap_or(false);
    let paths: Vec<std::path::PathBuf> = if is_list {
        read_json::<Vec<String>>(&p).unwrap_or_default().iter().map(|s| bm_core::plugin::resolve(Path::new(&job.project_dir), s)).collect()
    } else {
        vec![p]
    };
    paths.iter().filter(|p| p.is_file()).map(|p| bm_core::contract::VideoFile::probe(p)).collect()
}

/// 每支機位的聲音（多機位靠它對時）：表頭記的路徑在這台電腦上存在就用它；
/// 不存在（例如在 Colab 轉的骨架，表頭只有檔名）就照影片身分配回這個專案的原片。
/// 都找不到時是 None，並說明是哪一支（不留一個不存在的路徑給下游）。
fn camera_audio(job: &Job, files: &[std::path::PathBuf]) -> (Vec<Option<String>>, Vec<String>) {
    use bm_core::contract::{header_media, pair_with_videos, read_header};
    let headers: Vec<Option<Header>> = files.iter().map(|f| read_header(f).ok()).collect();
    let mut audio: Vec<Option<String>> =
        headers.iter().zip(files).map(|(h, f)| h.as_ref().and_then(|h| header_media(h, f)).map(|p| p.to_string_lossy().into_owned())).collect();
    let mut notes = Vec::new();
    if audio.iter().all(Option::is_some) {
        return (audio, notes);
    }
    let videos = local_videos(job);
    let all: Option<Vec<(Header, std::path::PathBuf)>> = headers.iter().zip(files).map(|(h, f)| h.clone().map(|h| (h, f.clone()))).collect();
    match all.ok_or_else(|| "有骨架檔的表頭讀不到".to_string()).and_then(|s| if videos.is_empty() { Err("專案裡沒有原片".into()) } else { pair_with_videos(&s, &videos) }) {
        Ok(pairs) => {
            for (k, (vi, _)) in pairs.iter().enumerate() {
                if audio[k].is_none() {
                    audio[k] = Some(videos[*vi].path.to_string_lossy().into_owned());
                }
            }
        }
        Err(e) => {
            for (k, a) in audio.iter().enumerate() {
                if a.is_none() {
                    notes.push(format!("機位 {} 找不到原片的聲音（{e}），多機位對時不能用這支", k + 1));
                }
            }
        }
    }
    (audio, notes)
}

/// 多機位：第一支是主機位（照單機位流程），每支機位另外寫一份到 cam<k>/，再列成 multicam.json。
fn import_multi(job: &Job, paths: &[String]) -> Result<PluginResult, String> {
    if paths.is_empty() {
        return Err("機位清單是空的".into());
    }
    let files: Vec<std::path::PathBuf> = paths.iter().map(|p| bm_core::plugin::resolve(Path::new(&job.project_dir), p)).collect();
    let (audio, audio_notes) = camera_audio(job, &files);
    let mut cams = Vec::new();
    let mut primary = None;
    for (k, p) in paths.iter().enumerate() {
        let c = parse_contract(&files[k])?;
        let dir = job.out(&format!("cam{}", k + 1));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let abs = |name: &str| dir.join(name).to_string_lossy().into_owned();
        c.store.write_to(&dir.join("pose2d.bmps")).map_err(|e| format!("寫骨架檔失敗：{e}"))?;
        write_json(&dir.join("video_meta.json"), &video_meta(&c))?;
        let mut e = CamEntry {
            camera_id: k as u32,
            source: p.clone(),
            pose2d: abs("pose2d.bmps"),
            video_meta: abs("video_meta.json"),
            court_corners: None,
            shuttle2d: None,
            racket2d: None,
            audio: audio[k].clone(),
        };
        if let Some(cc) = &c.court {
            write_json(&dir.join("court_corners.json"), cc)?;
            e.court_corners = Some(abs("court_corners.json"));
        }
        if !c.shuttle.t_us.is_empty() {
            write_json(&dir.join("shuttle2d.json"), &c.shuttle)?;
            e.shuttle2d = Some(abs("shuttle2d.json"));
        }
        if !c.racket.frames.is_empty() {
            bm_core::plugin::write_json_compact(&dir.join("racket2d.json"), &c.racket)?;
            e.racket2d = Some(abs("racket2d.json"));
        }
        cams.push(e);
        if k == 0 {
            primary = Some(c);
        }
    }
    let n = cams.len() as u64;
    // 清單裡引用的檔案（各機位的骨架、球、球拍、聲音）：下游的快取要連它們一起比對
    let deps: Vec<String> = cams
        .iter()
        .flat_map(|c| [Some(c.pose2d.clone()), Some(c.video_meta.clone()), c.court_corners.clone(), c.shuttle2d.clone(), c.racket2d.clone(), c.audio.clone()])
        .flatten()
        .collect();
    write_json(&job.out("multicam.json"), &MulticamFile { cameras: cams })?;
    let mut res = finish(job, primary.ok_or("沒有主機位")?)?;
    for note in audio_notes {
        res = res.message(note);
    }
    if n >= 2 {
        res = res.produce_with_deps(kinds::MULTICAM, "multicam.json", 1.0, 1.0, n, deps).message(format!("{n} 支機位（第 1 支當主機位）"));
    }
    Ok(res)
}

fn video_meta(c: &Collected) -> VideoMetaFile {
    let n = c.store.n_frames();
    let dur = match (c.store.times_us.first(), c.store.times_us.last()) {
        (Some(a), Some(b)) => (b - a) as f64 / 1e6,
        _ => 0.0,
    };
    VideoMetaFile { width: c.store.width, height: c.store.height, fps: c.store.fps, n_frames: n as u64, duration_s: dur, source: Some(c.source.clone()) }
}

/// 兩個表頭是不是同一支影片的同一份骨架（`producer` 只是產生者的備註，不算）。
fn same_stream(a: &Header, b: &Header) -> bool {
    a.schema == b.schema && a.camera_id == b.camera_id && a.video == b.video && a.skeleton == b.skeleton && a.audio == b.audio
}

/// 兩個表頭差在哪裡，給錯誤訊息用。
fn header_diff(a: &Header, b: &Header) -> String {
    let mut d: Vec<String> = Vec::new();
    if a.camera_id != b.camera_id {
        d.push(format!("機位 {} → {}", a.camera_id, b.camera_id));
    }
    if (a.video.width, a.video.height) != (b.video.width, b.video.height) {
        d.push(format!("畫面 {}×{} → {}×{}", a.video.width, a.video.height, b.video.width, b.video.height));
    }
    if a.video.fps != b.video.fps {
        d.push(format!("fps {} → {}", a.video.fps, b.video.fps));
    }
    if a.skeleton != b.skeleton {
        d.push(format!("骨架 {} → {}", a.skeleton, b.skeleton));
    }
    if a.schema != b.schema {
        d.push(format!("版本 {} → {}", a.schema, b.schema));
    }
    if d.is_empty() {
        d.push("影片或聲音檔不同".into());
    }
    d.join("、")
}

/// 資料是不是沒寫完：說好有結尾卻沒有（寫到一半被中斷、檔案只複製了一半）、或比影片短很多（影片尾端壞掉）
fn incomplete_note(header: &Header, end: Option<&bm_core::contract::EndRec>, n_frames: u64) -> Option<String> {
    let short = |got: u64, want: u64| want > 0 && (got as f64) < 0.95 * want as f64;
    match end {
        Some(e) if e.expected.is_some_and(|x| short(e.frames, x)) => Some(format!(
            "影片提早結束：標頭說有 {} 幀，只讀到 {} 幀（檔案可能沒錄完、下載不完整或尾端損毀），後面的部分沒有分析",
            e.expected.unwrap_or(0),
            e.frames
        )),
        None if header.has_end_record => {
            Some("疑似不完整：感知資料少了最後的結尾（影片轉骨架可能中途被中斷、或檔案只複製了一半），後半段可能不見了；建議重新跑「影片轉骨架」".into())
        }
        None if header.video.frames.is_some_and(|x| short(n_frames, x)) => Some(format!(
            "疑似不完整：只有 {n_frames} 幀的資料，表頭說影片有 {} 幀",
            header.video.frames.unwrap_or(0)
        )),
        _ => None,
    }
}

fn parse_contract(path: &Path) -> Result<Collected, String> {
    // 第一遍：只看類型與時間，收下表頭、球場、標註、片段對照（大檔案不整個放進記憶體）
    let mut header: Option<Header> = None;
    let mut court: Option<CourtRec> = None;
    let mut labels: Vec<LabelRec> = Vec::new();
    let mut tracks: Option<TracksRec> = None;
    let mut end: Option<bm_core::contract::EndRec> = None;
    let mut times: Vec<i64> = Vec::new();
    let mut unknown = 0usize;
    scan_jsonl(path, |no, line| {
        let pk: Peek = serde_json::from_str(line).map_err(|e| format!("{} 第 {no} 行格式錯誤：{e}", path.display()))?;
        match pk.kind.as_str() {
            "frame" => times.push(pk.t_us.ok_or_else(|| format!("{} 第 {no} 行：frame 缺少 t_us", path.display()))?),
            "header" | "court" | "label" | "tracks" | "end" => {
                match serde_json::from_str::<Record>(line).map_err(|e| format!("{} 第 {no} 行格式錯誤：{e}{}", path.display(), format_hint(&pk.kind)))? {
                    // 一個檔案只該有一支機位。第二個表頭內容不同，多半是把兩支機位的檔案併在一起：
                    // 照舊只認第一個表頭的話，兩支機位的畫面會混成一支（時間戳重複被「合併」），而且完全沒有提示。
                    Record::Header(h) => match &header {
                        None => header = Some(h),
                        Some(first) if same_stream(first, &h) => {}
                        Some(first) => {
                            return Err(format!(
                                "{} 第 {no} 行：同一個檔案裡出現第二個內容不同的表頭（{}），像是把兩支機位的檔案併在一起。請每支機位各傳一個檔案",
                                path.display(),
                                header_diff(first, &h)
                            ))
                        }
                    },
                    Record::Court(c) => court = Some(c),
                    Record::Label(l) => labels.push(l),
                    Record::Tracks(t) => tracks = Some(t),
                    Record::End(e) => end = Some(e),
                    Record::Frame(_) => {}
                }
            }
            _ => unknown += 1,
        }
        Ok(())
    })?;
    let header = header.ok_or("感知資料缺少 header 行")?;
    check_schema(&header.schema)?;
    let layout = Layout::from_name(&header.skeleton);
    if layout.is_none() && header.skeleton != "named" {
        return Err(format!("不認得的骨架排列「{}」（支援 coco17、halpe26、coco_wholebody133、blazepose33、named）", header.skeleton));
    }
    let (w, h) = (header.video.width, header.video.height);
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(format!("影片尺寸不合理：{w}×{h}"));
    }
    let n_records = times.len();
    times.sort_unstable();
    times.dedup();
    if times.is_empty() {
        return Err("感知資料沒有任何 frame".into());
    }
    let mut notes = Vec::new();
    if n_records > times.len() {
        notes.push(format!("{} 筆畫面的時間戳重複，已合併", n_records - times.len()));
    }
    if unknown > 0 {
        notes.push(format!("{unknown} 行是不認得的類型，略過"));
    }
    if let Some(why) = incomplete_note(&header, end.as_ref(), n_records as u64) {
        notes.push(why);
    }
    // 幀率：以時間戳為準（可變幀率的手機影片標示的 fps 常常不對）
    let mut dts: Vec<i64> = times.windows(2).map(|p| p[1] - p[0]).collect();
    let mut fps = header.video.fps;
    if !dts.is_empty() {
        dts.sort_unstable();
        let med = dts[dts.len() / 2].max(1) as f64;
        let measured = 1e6 / med;
        let gap = *dts.last().unwrap_or(&0) as f64 / 1e6;
        if !(fps.is_finite() && fps > 0.0 && fps <= 1000.0) || (measured / fps - 1.0).abs() > 0.1 {
            notes.push(format!("時間戳算出來約 {measured:.1} fps（檔案標示 {fps}），以時間戳為準"));
            fps = measured;
        }
        if gap > 1.0 {
            notes.push(format!("中間最長有 {gap:.1} 秒沒有資料（剪接或掉幀）"));
        }
    } else if !(fps.is_finite() && fps > 0.0 && fps <= 1000.0) {
        fps = 30.0;
    }

    // 第二遍：逐幀填進骨架檔；有片段對照就換成球員編號，同一幀同編號留分數高的
    let mut store = PoseStore::new(w, h, fps, times.clone());
    let mut shuttle = Shuttle2dFile::default();
    let mut racket = Racket2dFile::default();
    let mut dropped = 0usize;
    scan_jsonl(path, |no, line| {
        if !line.contains("\"frame\"") {
            return Ok(());
        }
        let Record::Frame(fr) = serde_json::from_str::<Record>(line).map_err(|e| format!("{} 第 {no} 行格式錯誤：{e}", path.display()))? else {
            return Ok(());
        };
        let fi = times.binary_search(&fr.t_us).map_err(|_| format!("{} 第 {no} 行：時間對不上", path.display()))?;
        let mut kept: Vec<(u32, &PersonRec)> = Vec::new();
        let mut persons: Vec<&PersonRec> = fr.persons.iter().collect();
        persons.sort_by(|a, b| b.score.unwrap_or(0.0).partial_cmp(&a.score.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
        for p in persons {
            let id = match &tracks {
                Some(t) => match t.get(p.track) {
                    Some(id) => id,
                    None => {
                        dropped += 1;
                        continue;
                    }
                },
                None => p.track,
            };
            if kept.iter().any(|(k, _)| *k == id) {
                dropped += 1;
                continue;
            }
            kept.push((id, p));
        }
        for (id, p) in kept {
            if let Some(rk) = &p.racket {
                if rk.len() == 5 && rk.iter().any(|q| q[2] > 0.0) {
                    racket.frames.push(RacketFrame { t_us: fr.t_us, track: id, pts: [rk[0], rk[1], rk[2], rk[3], rk[4]] });
                }
            }
            let tr = store.track_mut_or_insert(id);
            if let (Some(k), Some(l)) = (&p.kpts, layout) {
                for j in ALL_JOINTS {
                    if let Some(v) = l.source_index(j).and_then(|i| k.get(i)) {
                        if v[0].is_finite() && v[1].is_finite() {
                            tr.set(fi, j, v[0], v[1], v[2]);
                        }
                    }
                }
            }
            if let Some(named) = &p.named {
                for (name, v) in named {
                    if let Some(j) = Joint::from_name(name) {
                        tr.set(fi, j, v[0], v[1], v[2]);
                    }
                }
            }
            if let Some(b) = p.bbox {
                tr.set_bbox_h(fi, b[3]);
            }
        }
        if let Some(s) = fr.shuttle {
            shuttle.t_us.push(fr.t_us);
            shuttle.px.push([s[0], s[1]]);
            shuttle.conf.push(s[2]);
        }
        Ok(())
    })?;
    racket.frames.sort_by_key(|r| r.t_us);
    // 球的資料依時間排序（原檔不一定照順序）
    let mut order: Vec<usize> = (0..shuttle.t_us.len()).collect();
    order.sort_by_key(|&i| shuttle.t_us[i]);
    shuttle = Shuttle2dFile { t_us: order.iter().map(|&i| shuttle.t_us[i]).collect(), px: order.iter().map(|&i| shuttle.px[i]).collect(), conf: order.iter().map(|&i| shuttle.conf[i]).collect() };
    if let Some(t) = &tracks {
        let players: std::collections::BTreeSet<u32> = t.map.values().copied().collect();
        notes.push(format!("追蹤編號 {} 條 → 球員 {} 人（整條對應，不分時間）；{} 筆（路人、重複）略過", t.map.len(), players.len(), dropped));
    }
    let court = court.map(|c| CourtCornersFile { corners_px: c.corners_px, extra: c.extra.clone(), conf: c.conf, source: Some("perception".into()) });
    Ok(Collected { store, court, shuttle, labels, source: path.to_string_lossy().into_owned(), notes, racket })
}

fn import_gb(job: &Job, dir: &Path) -> Result<PluginResult, String> {
    let meta: serde_json::Value = read_json(&dir.join("metadata.json"))?;
    let fps = meta["video"]["fps"].as_f64().filter(|f| *f > 0.0).ok_or("metadata.json 缺 video.fps")?;
    let width = meta["video"]["width"].as_u64().unwrap_or(0) as u32;
    let height = meta["video"]["height"].as_u64().unwrap_or(0) as u32;
    let det_path = dir.join("detections.jsonl");
    let f = File::open(&det_path).map_err(|e| format!("讀不到 {}：{e}", det_path.display()))?;
    let mut rows: Vec<(i64, serde_json::Value)> = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line.map_err(|e| format!("第 {} 行讀取失敗：{e}", i + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&line).map_err(|e| format!("detections.jsonl 第 {} 行格式錯誤：{e}", i + 1))?;
        let frame = v["frame"].as_u64().ok_or(format!("第 {} 行缺 frame", i + 1))? as f64;
        // Good-Badminton 的幀號從 1 開始，time_sec = 幀號 ÷ fps；這裡改成第一幀 = 0
        let t_us = ((frame - 1.0) / fps * 1e6).round() as i64;
        rows.push((t_us, v));
    }
    rows.sort_by_key(|r| r.0);
    if rows.is_empty() {
        return Err("detections.jsonl 是空的".into());
    }
    let mut store = PoseStore::new(width, height, fps, rows.iter().map(|r| r.0).collect());
    let mut shuttle = Shuttle2dFile::default();
    let pt = |v: &serde_json::Value| -> Option<[f64; 2]> { Some([v.get(0)?.as_f64()?, v.get(1)?.as_f64()?]) };
    for (fi, (t, v)) in rows.iter().enumerate() {
        for (region, track) in [("lower", 1u32), ("upper", 2u32)] {
            let hands = &v["players"][region]["hands"];
            for (side, joint) in [("left", Joint::LeftWrist), ("right", Joint::RightWrist)] {
                if let Some(p) = pt(&hands[side]) {
                    // Good-Badminton 不輸出信心值，給 0.5 表示「有，但品質未知」
                    store.track_mut_or_insert(track).set(fi, joint, p[0], p[1], 0.5);
                }
            }
        }
        if let Some(p) = pt(&v["shuttlecock"]["image"]) {
            shuttle.t_us.push(*t);
            shuttle.px.push(p);
            shuttle.conf.push(0.5);
        }
    }
    let corners = meta["court"]["corners"].as_array().filter(|a| a.len() == 4).map(|a| a.iter().filter_map(pt).collect::<Vec<_>>());
    // 角點順序：左上、右上、右下、左下（＝遠左、遠右、近右、近左）→ 本系統：近左、近右、遠右、遠左
    let court = corners.filter(|c| c.len() == 4).map(|c| CourtCornersFile {
        corners_px: [c[3], c[2], c[1], c[0]],
        extra: BTreeMap::new(),
        conf: Some(0.7),
        source: Some("good-badminton".into()),
    });
    let notes = vec![
        "Good-Badminton 只輸出球員重心、雙手與球，沒有腳踝：步法類分析會被擋下，需要全身姿態模型".to_string(),
        "Good-Badminton 每個半場只保留一人，雙打資料不完整".to_string(),
        "時間由幀號 ÷ fps 推得（假設固定幀率），第一幀已校正為 0".to_string(),
    ];
    finish(job, Collected { store, court, shuttle, labels: Vec::new(), source: dir.to_string_lossy().into_owned(), notes, racket: Racket2dFile::default() })
}

fn frac_frames(n: usize, pred: impl Fn(usize) -> bool) -> f64 {
    if n == 0 {
        return 0.0;
    }
    (0..n).filter(|f| pred(*f)).count() as f64 / n as f64
}

fn seen(t: &TrackData, f: usize, j: Joint) -> Option<f64> {
    t.raw(f, j).map(|v| v[2] as f64).filter(|c| *c >= CONF)
}

fn finish(job: &Job, c: Collected) -> Result<PluginResult, String> {
    // 不讀「哪個是你」：匯入結果跟身分無關，改身分時可以直接沿用（快取）。
    // 覆蓋率取最好的那個人；每個人各自的覆蓋率寫在訊息裡，步法外掛會再逐球判斷看不看得到。
    let n = c.store.n_frames();
    let picked: Vec<&TrackData> = c.store.tracks.iter().collect();
    let per_track: Vec<(u32, f64)> =
        picked.iter().map(|t| (t.id, frac_frames(n, |f| LOWER_BODY.iter().filter(|j| seen(t, f, **j).is_some()).count() >= 4))).collect();
    let lower_cov = per_track.iter().map(|x| x.1).fold(0.0, f64::max);
    let wrist_cov = picked
        .iter()
        .map(|t| frac_frames(n, |f| seen(t, f, Joint::LeftWrist).is_some() || seen(t, f, Joint::RightWrist).is_some()))
        .fold(0.0, f64::max);
    let mean_conf = |joints: &[Joint]| -> f64 {
        let mut s = 0.0;
        let mut k = 0usize;
        for t in &picked {
            for f in 0..n {
                for j in joints {
                    if let Some(cf) = seen(t, f, *j) {
                        s += cf;
                        k += 1;
                    }
                }
            }
        }
        if k == 0 {
            0.0
        } else {
            s / k as f64
        }
    };

    c.store.write_to(&job.out("pose2d.bmps")).map_err(|e| format!("寫骨架檔失敗：{e}"))?;
    write_json(&job.out("video_meta.json"), &video_meta(&c))?;
    let mut res = PluginResult::ok().produce(kinds::VIDEO_META, "video_meta.json", 1.0, 1.0, n as u64);
    if c.store.fps >= 100.0 {
        res = res.produce(kinds::HIGH_FPS, "video_meta.json", 1.0, 1.0, c.store.fps.round() as u64);
    }
    if !c.racket.frames.is_empty() {
        bm_core::plugin::write_json_compact(&job.out("racket2d.json"), &c.racket)?;
        res = res.produce(kinds::RACKET2D, "racket2d.json", 0.8, 1.0, c.racket.frames.len() as u64);
    }
    if lower_cov > 0.0 {
        res = res.produce(kinds::POSE2D, "pose2d.bmps", mean_conf(&ALL_JOINTS), lower_cov, n as u64);
    }
    if wrist_cov > 0.0 {
        res = res.produce(kinds::WRISTS2D, "pose2d.bmps", mean_conf(&[Joint::LeftWrist, Joint::RightWrist]), wrist_cov, n as u64);
    }
    let has_court = c.court.is_some();
    if let Some(cc) = &c.court {
        write_json(&job.out("court_corners.json"), cc)?;
        res = res.produce(kinds::COURT_CORNERS, "court_corners.json", cc.conf.unwrap_or(0.8), 1.0, 4 + cc.extra.len() as u64);
    }
    if !c.shuttle.t_us.is_empty() {
        write_json(&job.out("shuttle2d.json"), &c.shuttle)?;
        res = res.produce(kinds::SHUTTLE2D, "shuttle2d.json", 0.5, c.shuttle.t_us.len() as f64 / n.max(1) as f64, c.shuttle.t_us.len() as u64);
    }
    if !c.labels.is_empty() {
        write_json(&job.out("outcomes.json"), &OutcomesFile { labels: c.labels.clone() })?;
        res = res.produce(kinds::OUTCOMES, "outcomes.json", 1.0, 1.0, c.labels.len() as u64);
    }
    let good = c.labels.iter().filter(|l| l.outcome == Outcome::Good).count();
    res = res.message(format!(
        "{} 幀、{} 人；全身骨架覆蓋 {}、手腕 {:.0}%；球場角點：{}；球：{} 幀；結果標註：{} 筆（好 {}）",
        n,
        c.store.tracks.len(),
        per_track.iter().map(|(id, v)| format!("編號 {id} {:.0}%", v * 100.0)).collect::<Vec<_>>().join("、"),
        wrist_cov * 100.0,
        if has_court { "有" } else { "無" },
        c.shuttle.t_us.len(),
        c.labels.len(),
        good
    ));
    for note in c.notes {
        res = res.message(note);
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    #[test]
    fn unfinished_contracts_are_flagged() {
        use bm_core::contract::EndRec;
        let mut h: Header = serde_json::from_value(serde_json::json!({
            "schema": "bmcoach.perception/0.1", "video": { "width": 1920, "height": 1080, "fps": 30.0 }, "skeleton": "coco17"
        }))
        .unwrap();
        assert_eq!(super::incomplete_note(&h, None, 10), None, "舊檔沒說會有結尾：不檢查");
        h.has_end_record = true;
        assert!(super::incomplete_note(&h, None, 10).unwrap().contains("少了最後的結尾"), "停在行與行之間：每行都合法，但結尾不見了");
        let cut = EndRec { frames: 2000, expected: Some(18000) };
        assert!(super::incomplete_note(&h, Some(&cut), 2000).unwrap().contains("只讀到 2000 幀"));
        assert_eq!(super::incomplete_note(&h, Some(&EndRec { frames: 17990, expected: Some(18000) }), 17990), None);
        h.has_end_record = false;
        h.video.frames = Some(9000);
        assert!(super::incomplete_note(&h, None, 300).unwrap().contains("表頭說影片有 9000 幀"));
    }

    use super::*;
    use bm_core::contract::SCHEMA;
    use bm_core::signal::SignalEntry;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bm-import-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 17 點骨架、兩個人；`raw_ids`：每幀用的原始片段編號；`times`：時間戳（微秒）。
    fn contract(path: &Path, schema: &str, times: &[i64], raw_ids: &[(u32, u32)], map: Option<&str>, fps: f64) {
        let mut s = format!(
            "{{\"type\":\"header\",\"schema\":\"{schema}\",\"camera_id\":0,\"video\":{{\"width\":1280,\"height\":720,\"fps\":{fps}}},\"skeleton\":\"coco17\"}}\n"
        );
        s.push_str("{\"type\":\"court\",\"corners_px\":[[200,650],[1080,650],[900,300],[380,300]],\"conf\":0.9}\n");
        for (i, &t) in times.iter().enumerate() {
            let (a, b) = raw_ids[i % raw_ids.len()];
            let k = |x: f64, y: f64| (0..17).map(|j| format!("[{:.1},{:.1},0.9]", x + j as f64, y + j as f64 * 3.0)).collect::<Vec<_>>().join(",");
            s.push_str(&format!(
                "{{\"type\":\"frame\",\"t_us\":{t},\"persons\":[{{\"track\":{a},\"score\":0.9,\"bbox\":[600,500,80,180],\"kpts\":[{}]}},{{\"track\":{b},\"score\":0.8,\"bbox\":[640,250,40,90],\"kpts\":[{}]}},{{\"track\":77,\"score\":0.3,\"bbox\":[100,100,20,40],\"kpts\":[{}]}}]}}\n",
                k(600.0, 500.0),
                k(640.0, 250.0),
                k(100.0, 100.0)
            ));
        }
        if let Some(m) = map {
            s.push_str(&format!("{{\"type\":\"tracks\",\"map\":{m}}}\n"));
        }
        std::fs::write(path, s).unwrap();
    }

    fn job(dir: &Path, kind: &str, file: &Path) -> Job {
        let mut inputs = BTreeMap::new();
        inputs.insert(kind.to_string(), SignalEntry { kind: kind.into(), file: file.to_string_lossy().into_owned(), quality: 1.0, coverage: 1.0, n: 1, producer: "user".into(), note_zh: None, deps: Vec::new() });
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        Job { protocol: 1, plugin: "import".into(), project_dir: dir.to_string_lossy().into_owned(), out_dir: out.to_string_lossy().into_owned(), inputs, params: serde_json::Value::Null }
    }

    #[test]
    fn track_map_renumbers_and_drops_strangers() {
        let d = tmp("map");
        let f = d.join("cam1.perception.jsonl");
        let times: Vec<i64> = (0..60).map(|i| i * 33_333).collect();
        // 近端的人中途換了片段編號（5 → 9），對照把兩段都併成 1；77 是路人，不在對照裡
        let ids: Vec<(u32, u32)> = (0..60).map(|i| if i < 30 { (5, 7) } else { (9, 7) }).collect();
        contract(&f, SCHEMA, &times, &ids, Some(r#"{"5":1,"9":1,"7":2}"#), 30.0);
        let c = parse_contract(&f).unwrap();
        let mut got: Vec<u32> = c.store.tracks.iter().map(|t| t.id).collect();
        got.sort();
        assert_eq!(got, vec![1, 2], "只留 1、2 號，路人丟掉");
        assert!(c.notes.iter().any(|n| n.contains("球員 2 人")), "{:?}", c.notes);
    }

    #[test]
    fn duplicate_ids_in_one_frame_keep_higher_score() {
        let d = tmp("dup");
        let f = d.join("a.jsonl");
        let times: Vec<i64> = (0..20).map(|i| i * 33_333).collect();
        // 兩個片段在同一幀都對到 1 號（追蹤器分裂）：留分數高的
        contract(&f, SCHEMA, &times, &[(5, 6)], Some(r#"{"5":1,"6":1}"#), 30.0);
        let c = parse_contract(&f).unwrap();
        assert_eq!(c.store.tracks.len(), 1);
        let t = &c.store.tracks[0];
        let p = t.joint(3, bm_core::skeleton::Joint::Nose, 0.3).get().expect("有鼻子");
        assert!((p[0] - 600.0).abs() < 1e-6, "留下的是分數 0.9 的那個人（x=600），不是 0.8 的（x=640）：{}", p[0]);
    }

    #[test]
    fn variable_frame_rate_uses_timestamps() {
        let d = tmp("vfr");
        let f = d.join("v.jsonl");
        let mut times = Vec::new();
        let mut t = 0i64;
        for i in 0..90 {
            times.push(t);
            t += if i % 2 == 0 { 25_000 } else { 41_667 }; // 平均約 30 fps，標示 60
        }
        contract(&f, SCHEMA, &times, &[(1, 2)], None, 60.0);
        let c = parse_contract(&f).unwrap();
        assert!(c.notes.iter().any(|n| n.contains("以時間戳為準")), "{:?}", c.notes);
        assert!(c.store.fps < 45.0, "fps 要以時間戳為準：{}", c.store.fps);
        assert_eq!(c.store.times_us, times, "時間戳原樣保留");
    }

    #[test]
    fn schema_must_match_exactly_and_bad_header_is_clear() {
        let d = tmp("schema");
        let f = d.join("s.jsonl");
        contract(&f, "bmcoach.perception/0.1-beta", &[0, 33_333, 66_666], &[(1, 2)], None, 30.0);
        let e = parse_contract(&f).err().expect("版本不完全相同要拒絕");
        assert!(e.contains("不認得的感知資料版本"), "{e}");
        let g = d.join("bad.jsonl");
        std::fs::write(&g, "{\"type\":\"header\",\"schema\":\"bmcoach.perception/0.1\",\"video\":{\"width\":0,\"height\":720,\"fps\":30},\"skeleton\":\"coco17\"}\n{\"type\":\"frame\",\"t_us\":0,\"persons\":[]}\n").unwrap();
        assert!(parse_contract(&g).err().unwrap().contains("影片尺寸不合理"));
    }

    #[test]
    fn two_cameras_glued_into_one_file_are_rejected() {
        let d = tmp("glued");
        let times: Vec<i64> = (0..30).map(|i| i * 33_333).collect();
        let (a, b) = (d.join("cam1.jsonl"), d.join("cam2.jsonl"));
        contract(&a, SCHEMA, &times, &[(1, 2)], None, 30.0);
        contract(&b, SCHEMA, &times, &[(1, 2)], None, 30.0);
        // 第二支機位：編號 1、畫面不同
        let second = std::fs::read_to_string(&b).unwrap().replacen("\"camera_id\":0", "\"camera_id\":1", 1).replacen("\"width\":1280,\"height\":720", "\"width\":1920,\"height\":1080", 1);
        let glued = d.join("both.jsonl");
        std::fs::write(&glued, format!("{}{}", std::fs::read_to_string(&a).unwrap(), second)).unwrap();
        let e = parse_contract(&glued).err().expect("兩支機位併在一起要拒絕，不能默默混成一支");
        assert!(e.contains("第二個內容不同的表頭") && e.contains("機位 0 → 1") && e.contains("每支機位各傳一個檔案"), "{e}");
        assert!(e.contains("第 33 行"), "要指出是第幾行（第 1 行表頭、第 2 行球場、30 幀、第 33 行是第二個表頭）：{e}");
    }

    /// tracks 行、表頭 audio 寫錯格式：錯誤訊息要附正確寫法（以前只有 JSON 解析的英文原文）。
    #[test]
    fn wrong_tracks_or_audio_format_shows_the_right_way() {
        let d = tmp("hint");
        let times: Vec<i64> = (0..10).map(|i| i * 33_333).collect();
        let a = d.join("cam1.jsonl");
        contract(&a, SCHEMA, &times, &[(1, 2)], None, 30.0);
        let text = std::fs::read_to_string(&a).unwrap();
        let f = d.join("rows.jsonl");
        std::fs::write(&f, format!("{text}{{\"type\":\"tracks\",\"rows\":[{{\"from\":0,\"to\":30,\"track\":1}}]}}\n")).unwrap();
        let e = parse_contract(&f).err().unwrap();
        assert!(e.contains("\"map\"") && e.contains("不分時間"), "{e}");
        let g = d.join("audio.jsonl");
        std::fs::write(&g, text.replacen("\"skeleton\":\"coco17\"", "\"skeleton\":\"coco17\",\"audio\":{\"path\":\"x.wav\"}", 1)).unwrap();
        let e = parse_contract(&g).err().unwrap();
        assert!(e.contains("路徑字串"), "{e}");
    }

    /// 影片轉骨架（本機外掛、Colab 單獨執行都一樣）寫完會在最後加一行 `{"type":"end",...}`，
    /// 表頭寫 has_end_record: true。完整的檔案不能被說成「不完整」，也不能有「不認得的類型」。
    #[test]
    fn complete_file_with_end_record_has_no_warnings() {
        let d = tmp("endrec");
        let times: Vec<i64> = (0..30).map(|i| i * 33_333).collect();
        let f = d.join("cam1.perception.jsonl");
        contract(&f, SCHEMA, &times, &[(1, 2)], None, 30.0);
        let text = std::fs::read_to_string(&f).unwrap().replacen("\"skeleton\":\"coco17\"", "\"skeleton\":\"coco17\",\"has_end_record\":true", 1);
        std::fs::write(&f, format!("{text}{{\"type\":\"end\",\"frames\":30,\"expected\":30}}\n")).unwrap();
        let c = parse_contract(&f).unwrap();
        assert_eq!(c.store.n_frames(), 30);
        let notes = c.notes.join("｜");
        assert!(!notes.contains("不完整") && !notes.contains("不認得"), "完整的檔案不該有警告：{notes}");
        // 對照：同一個檔案少了結尾那一行，就要提醒
        std::fs::write(&f, &text).unwrap();
        assert!(parse_contract(&f).unwrap().notes.join("｜").contains("少了最後的結尾"));
    }

    #[test]
    fn repeated_identical_header_is_harmless() {
        let d = tmp("rehead");
        let times: Vec<i64> = (0..30).map(|i| i * 33_333).collect();
        let a = d.join("cam1.jsonl");
        contract(&a, SCHEMA, &times, &[(1, 2)], None, 30.0);
        let text = std::fs::read_to_string(&a).unwrap();
        let header_line = text.lines().next().unwrap().to_string();
        // 同一支機位的表頭再出現一次（例如分段寫檔又接起來），內容一樣：照常匯入；producer 不同也算同一支
        let again = header_line.replace("\"skeleton\":\"coco17\"", "\"skeleton\":\"coco17\",\"producer\":{\"name\":\"x\"}");
        let f = d.join("again.jsonl");
        let mut lines: Vec<&str> = text.lines().collect();
        lines.insert(10, &again);
        std::fs::write(&f, lines.join("\n") + "\n").unwrap();
        let c = parse_contract(&f).unwrap();
        assert_eq!(c.store.n_frames(), 30);
    }

    #[test]
    fn two_skeleton_files_become_two_cameras() {
        let d = tmp("multi");
        let times: Vec<i64> = (0..40).map(|i| i * 33_333).collect();
        let (a, b) = (d.join("cam1.jsonl"), d.join("cam2.jsonl"));
        contract(&a, SCHEMA, &times, &[(1, 2)], None, 30.0);
        contract(&b, SCHEMA, &times, &[(1, 2)], None, 30.0);
        // 清單裡用相對路徑：以專案資料夾為準
        let list = d.join("perception_contract.json");
        std::fs::write(&list, "[\"cam1.jsonl\", \"cam2.jsonl\"]").unwrap();
        let j = job(&d, kinds::PERCEPTION_CONTRACT, &list);
        let res = run(&j).unwrap();
        assert!(res.produced.iter().any(|p| p.kind == kinds::MULTICAM), "要產生多機位清單");
        let mc: bm_core::files::MulticamFile = read_json(&Path::new(&j.out_dir).join("multicam.json")).unwrap();
        assert_eq!(mc.cameras.len(), 2);
    }

    /// Colab 轉的骨架：表頭的聲音只有檔名，在這台電腦上找不到；用影片身分配回專案裡的原片，
    /// 多機位才對得了時。沒有原片時聲音留空並說明，不留一個不存在的路徑給下游。
    #[test]
    fn colab_cameras_get_their_audio_back_from_the_local_videos() {
        let d = tmp("multi-colab");
        let times: Vec<i64> = (0..40).map(|i| i * 33_333).collect();
        let vids = d.join("videos");
        std::fs::create_dir_all(&vids).unwrap();
        let (va, vb) = (vids.join("near.mp4"), vids.join("far.mp4"));
        std::fs::write(&va, vec![1u8; 5000]).unwrap();
        std::fs::write(&vb, vec![2u8; 5000]).unwrap();
        let colab = d.join("colab");
        std::fs::create_dir_all(&colab).unwrap();
        for (f, v) in [("near.perception.jsonl", &va), ("far.perception.jsonl", &vb)] {
            let path = colab.join(f);
            contract(&path, SCHEMA, &times, &[(1, 2)], None, 30.0);
            let text = std::fs::read_to_string(&path).unwrap();
            let name = v.file_name().unwrap().to_string_lossy();
            let id = bm_core::contract::video_id(v).unwrap();
            let header = text.lines().next().unwrap().replace(
                "\"fps\":30}",
                &format!("\"fps\":30,\"path\":\"{name}\",\"name\":\"{name}\",\"size_bytes\":5000,\"id\":\"{id}\"}},\"audio\":\"{name}\""),
            );
            let rest: Vec<&str> = text.lines().skip(1).collect();
            std::fs::write(&path, format!("{header}\n{}\n", rest.join("\n"))).unwrap();
        }
        let list = d.join("perception_contract.json");
        std::fs::write(&list, "[\"colab/near.perception.jsonl\", \"colab/far.perception.jsonl\"]").unwrap();
        // 沒有原片：聲音留空、有說明
        let j = job(&d, kinds::PERCEPTION_CONTRACT, &list);
        let res = run(&j).unwrap();
        let mc: bm_core::files::MulticamFile = read_json(&Path::new(&j.out_dir).join("multicam.json")).unwrap();
        assert!(mc.cameras.iter().all(|c| c.audio.is_none()), "找不到的聲音不能留假路徑：{:?}", mc.cameras.iter().map(|c| &c.audio).collect::<Vec<_>>());
        assert!(res.messages_zh.iter().any(|m| m.contains("找不到原片的聲音")), "{:?}", res.messages_zh);
        // 有原片（順序跟骨架相反）：照影片身分配回
        let mut j = job(&d, kinds::PERCEPTION_CONTRACT, &list);
        let vlist = d.join("video.json");
        std::fs::write(&vlist, format!("[{:?}, {:?}]", vb.to_string_lossy(), va.to_string_lossy())).unwrap();
        j.inputs.insert(kinds::VIDEO.into(), SignalEntry { kind: kinds::VIDEO.into(), file: vlist.to_string_lossy().into_owned(), quality: 1.0, coverage: 1.0, n: 2, producer: "user".into(), note_zh: None, deps: Vec::new() });
        run(&j).unwrap();
        let mc: bm_core::files::MulticamFile = read_json(&Path::new(&j.out_dir).join("multicam.json")).unwrap();
        assert_eq!(mc.cameras[0].audio.as_deref(), Some(va.to_string_lossy().as_ref()));
        assert_eq!(mc.cameras[1].audio.as_deref(), Some(vb.to_string_lossy().as_ref()));
    }
}
