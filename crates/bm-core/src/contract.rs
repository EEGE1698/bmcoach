//! 感知資料合約 `bmcoach.perception/0.1`（JSONL，一行一筆）。
//!
//! 任何姿態／球偵測工具（Python、Rust 都行）只要輸出這個格式，就能接進系統。
//! 詳見 `docs/PERCEPTION_CONTRACT.md`。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

pub const SCHEMA: &str = "bmcoach.perception/0.1";
/// 認得的版本（完全相同才算；`bmcoach.perception/0.1-beta` 之類的不算）。
pub const KNOWN_SCHEMAS: &[&str] = &[SCHEMA];

pub fn check_schema(s: &str) -> Result<(), String> {
    if KNOWN_SCHEMAS.contains(&s) {
        Ok(())
    } else {
        Err(format!("不認得的感知資料版本「{s}」（支援：{}）", KNOWN_SCHEMAS.join("、")))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Record {
    Header(Header),
    Court(CourtRec),
    Frame(FrameRec),
    Label(LabelRec),
    Tracks(TracksRec),
    End(EndRec),
}

/// 寫完時的最後一行：實際讀到幾幀、影片標頭宣稱幾幀。表頭說會寫（`has_end_record`）卻沒有這一行＝檔案沒寫完。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndRec {
    pub frames: u64,
    #[serde(default)]
    pub expected: Option<u64>,
}

/// 追蹤編號 → 球員編號的對照（通常在檔案最後一行：要看完整支影片才知道誰是誰）。
/// 整條追蹤對應一位球員，不分時間（同一個追蹤編號中途換人無法表達）。
/// 有這一行時，匯入會把每個人的 `track` 換成對照的編號；對照裡沒有的編號（路人、誤判）丟掉。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TracksRec {
    pub map: BTreeMap<String, u32>,
}

impl TracksRec {
    pub fn get(&self, track: u32) -> Option<u32> {
        self.map.get(&track.to_string()).copied()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub schema: String,
    #[serde(default)]
    pub camera_id: u32,
    pub video: VideoInfo,
    /// `coco17`、`halpe26`、`coco_wholebody133`，或 `named`（只有具名的部分關節）
    pub skeleton: String,
    #[serde(default)]
    pub producer: Option<serde_json::Value>,
    /// 這支機位的聲音（WAV 或影片）的路徑字串；只給多機位對時用，不會自動當成擊球聲來源
    /// （建專案時若沒有另外給聲音來源，會自動把它加成擊球聲來源）。沒填時用 `video.path`。
    #[serde(default)]
    pub audio: Option<String>,
    /// 這個檔案最後會有一行 `{"type":"end",...}`；沒看到就是中途被中斷（舊檔沒有這個欄位，不檢查）
    #[serde(default)]
    pub has_end_record: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    #[serde(default)]
    pub path: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// 影片標頭宣稱的總幀數（知道的話）
    #[serde(default)]
    pub frames: Option<u64>,
    /// 影片身分（`video_id` 算的 `ht1:<64 個十六進位字>`）：換裝置、換資料夾、改檔名都不變。
    /// 在其他裝置（Colab）轉好的骨架，回到本機靠它配回原片
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// 原片檔名（不含資料夾）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 原片大小（bytes）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// 長度（秒；幀數÷幀率）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
}

/// 影片身分：只看內容，換裝置、換資料夾、改檔名都不變。
/// SHA-256(`"bmcoach-video-id/1\n"` ＋ 檔案大小（十進位）＋ `"\n"` ＋ 前 1 MiB ＋ 後 1 MiB)；不超過 2 MiB 時整個檔案只算一次。
/// 影片轉骨架（plugins/perception/perception.py 的 `video_identity`）用同一個算法，兩邊的測試用同一組資料對答案。
pub fn video_id(path: &Path) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    const EDGE: u64 = 1 << 20;
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut h = crate::sha256::Sha256::new();
    h.update(b"bmcoach-video-id/1\n");
    h.update(format!("{size}\n").as_bytes());
    if size <= 2 * EDGE {
        let mut all = Vec::with_capacity(size as usize);
        f.read_to_end(&mut all)?;
        h.update(&all);
    } else {
        let mut buf = vec![0u8; EDGE as usize];
        f.read_exact(&mut buf)?;
        h.update(&buf);
        f.seek(SeekFrom::Start(size - EDGE))?;
        f.read_exact(&mut buf)?;
        h.update(&buf);
    }
    Ok(format!("ht1:{}", h.finish_hex()))
}

/// 四個外角的像素座標，順序固定：近左、近右、遠右、遠左（從主機位看）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CourtRec {
    pub corners_px: [[f64; 2]; 4],
    #[serde(default)]
    pub conf: Option<f64>,
    /// 其他已知點（名稱見 `CourtPoint::name`），用來驗算標定。
    #[serde(default)]
    pub extra: BTreeMap<String, [f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameRec {
    #[serde(default)]
    pub i: Option<u64>,
    /// 影片時間（微秒），用實際的 PTS，不要用「幀號 ÷ fps」。
    pub t_us: i64,
    #[serde(default)]
    pub persons: Vec<PersonRec>,
    /// 球的像素座標與信心。
    #[serde(default)]
    pub shuttle: Option<[f64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersonRec {
    pub track: u32,
    /// [x, y, w, h]
    #[serde(default)]
    pub bbox: Option<[f64; 4]>,
    /// 依 header 的 skeleton 排列，每點 [x, y, 信心]；看不到的點可寫 null
    #[serde(default, deserialize_with = "de_kpts")]
    pub kpts: Option<Vec<[f64; 3]>>,
    /// 只有部分關節時用名稱（例：`left_wrist`）
    #[serde(default, deserialize_with = "de_named")]
    pub named: Option<BTreeMap<String, [f64; 3]>>,
    /// 球拍 5 點 [握柄尾、拍喉、拍頭頂、拍框左、拍框右]，每點 [x, y, 信心]
    #[serde(default, deserialize_with = "de_kpts")]
    pub racket: Option<Vec<[f64; 3]>>,
    /// 偵測信心；對照後同一幀出現兩個同編號的人時，留分數高的
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
}

/// null 座標 → NaN、null 信心 → 0（看不到）。
fn fix_point(p: [Option<f64>; 3]) -> [f64; 3] {
    match (p[0], p[1]) {
        (Some(x), Some(y)) => [x, y, p[2].unwrap_or(0.0)],
        _ => [f64::NAN, f64::NAN, 0.0],
    }
}

fn de_kpts<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Vec<[f64; 3]>>, D::Error> {
    let raw: Option<Vec<[Option<f64>; 3]>> = Option::deserialize(d)?;
    Ok(raw.map(|v| v.into_iter().map(fix_point).collect()))
}

fn de_named<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<BTreeMap<String, [f64; 3]>>, D::Error> {
    let raw: Option<BTreeMap<String, [Option<f64>; 3]>> = Option::deserialize(d)?;
    Ok(raw.map(|m| m.into_iter().map(|(k, v)| (k, fix_point(v))).collect()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Good,
    Bad,
}

/// 一球的結果標註（之後可由球軌跡自動產生；現在可由使用者或示範資料提供）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelRec {
    pub t_us: i64,
    pub track: u32,
    pub outcome: Outcome,
    #[serde(default)]
    pub note: Option<String>,
}

/// 一行一行讀，不把整個檔案放進記憶體（兩小時的影片有幾十萬行）。`f(行號, 內容)`；空行跳過。
pub fn scan_jsonl(path: &Path, mut f: impl FnMut(usize, &str) -> Result<(), String>) -> Result<(), String> {
    let file = File::open(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let mut reader = BufReader::with_capacity(1 << 16, file);
    let mut line = String::new();
    let mut no = 0usize;
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| format!("{} 第 {} 行讀取失敗：{e}", path.display(), no + 1))?;
        if n == 0 {
            return Ok(());
        }
        no += 1;
        // Windows 記事本另存的 UTF-8 檔，開頭常有 BOM（EF BB BF）；trim 不會去掉它
        let raw = if no == 1 { line.strip_prefix('\u{feff}').unwrap_or(&line) } else { &line };
        let s = raw.trim();
        if !s.is_empty() {
            f(no, s)?;
        }
    }
}

/// 只看一行的類型與時間（掃第一遍用，不建立骨架資料）。
#[derive(Debug, Deserialize)]
pub struct Peek {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub t_us: Option<i64>,
}

/// 逐行讀取；錯誤訊息帶行號。
pub fn read_jsonl(path: &Path) -> Result<Vec<Record>, String> {
    let f = File::open(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let mut out = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line.map_err(|e| format!("{} 第 {} 行讀取失敗：{e}", path.display(), i + 1))?;
        let raw = if i == 0 { line.strip_prefix('\u{feff}').unwrap_or(&line) } else { &line };
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        let rec: Record =
            serde_json::from_str(s).map_err(|e| format!("{} 第 {} 行格式錯誤：{e}", path.display(), i + 1))?;
        out.push(rec);
    }
    Ok(out)
}

/// 讀骨架資料的第一行表頭（開頭的 UTF-8 BOM 會去掉）。
pub fn read_header(path: &Path) -> Result<Header, String> {
    let f = File::open(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let mut first = String::new();
    BufReader::new(f).read_line(&mut first).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    let line = first.strip_prefix('\u{feff}').unwrap_or(&first).trim();
    match serde_json::from_str::<Record>(line) {
        Ok(Record::Header(h)) => Ok(h),
        Ok(_) => Err(format!("{} 第一行不是表頭", path.display())),
        Err(e) => Err(format!("{} 表頭格式錯誤：{e}", path.display())),
    }
}

/// 表頭記的聲音（`audio`，沒有就 `video.path`）在這台電腦上實際存在的位置；相對路徑以骨架檔所在資料夾為準。
pub fn header_media(header: &Header, skeleton: &Path) -> Option<std::path::PathBuf> {
    let a = header.audio.clone().or(header.video.path.clone())?;
    let ap = Path::new(&a);
    let p = if ap.is_absolute() { ap.to_path_buf() } else { skeleton.parent().unwrap_or(Path::new(".")).join(ap) };
    p.is_file().then_some(p)
}

/// 配對用的原片：路徑＋影片身分（算不出來時是 None）。
#[derive(Debug, Clone)]
pub struct VideoFile {
    pub path: std::path::PathBuf,
    pub id: Option<String>,
    pub size: Option<u64>,
}

impl VideoFile {
    pub fn probe(path: &Path) -> Self {
        VideoFile { path: path.to_path_buf(), id: video_id(path).ok(), size: std::fs::metadata(path).ok().map(|m| m.len()) }
    }
    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

/// 骨架怎麼配到原片的（依可信度排）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairBy {
    /// 表頭記的路徑就是這支影片（這台電腦轉的）
    Path,
    /// 影片身分相同（換裝置、換資料夾、改檔名都配得到）
    Identity,
    /// 檔名和大小都一樣（舊格式沒有影片身分時）
    NameAndSize,
    /// 只有檔名一樣（舊格式連大小都沒有）
    Name,
}

impl PairBy {
    pub fn zh(self) -> &'static str {
        match self {
            PairBy::Path => "依路徑",
            PairBy::Identity => "依影片身分",
            PairBy::NameAndSize => "依檔名與大小",
            PairBy::Name => "依檔名（舊格式沒有影片身分）",
        }
    }
}

/// 把骨架配回原片：回傳每份骨架對到第幾支影片。規則（由嚴到寬，一支影片只能配一份骨架）：
/// 表頭路徑就是這支影片 → 影片身分相同 → 檔名與大小相同 → 舊格式只比檔名。
/// 數量不一樣、有骨架找不到原片、兩份骨架搶同一支影片，都回錯誤（不配一半就開始分析）。
pub fn pair_with_videos(skeletons: &[(Header, std::path::PathBuf)], videos: &[VideoFile]) -> Result<Vec<(usize, PairBy)>, String> {
    let show = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if skeletons.len() != videos.len() {
        let what = if skeletons.len() < videos.len() { "有影片沒有對應的骨架" } else { "有骨架沒有對應的影片" };
        return Err(format!(
            "{} 支影片、{} 份骨架：{what}。每支影片都要有自己的骨架（同一批在 Colab 轉），或者只丟影片，讓這台電腦自己轉",
            videos.len(),
            skeletons.len()
        ));
    }
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let mut taken: Vec<Option<usize>> = vec![None; videos.len()];
    let mut out = Vec::new();
    for (si, (h, sp)) in skeletons.iter().enumerate() {
        let by_path = header_media(h, sp).map(|m| canon(&m)).and_then(|m| videos.iter().position(|v| canon(&v.path) == m)).map(|i| (i, PairBy::Path));
        let by_id = || h.video.id.as_ref().and_then(|id| videos.iter().position(|v| v.id.as_deref() == Some(id))).map(|i| (i, PairBy::Identity));
        // 檔名：表頭的 name，沒有就從記錄的路徑取（別台電腦的路徑，/ 和 \ 都可能是分隔符）
        let last_part = |s: &String| s.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(String::from);
        let name = h.video.name.clone().or_else(|| h.video.path.as_ref().and_then(last_part)).or_else(|| h.audio.as_ref().and_then(last_part));
        let by_name = || {
            let name = name.as_deref()?;
            let same = |v: &VideoFile| v.name() == name;
            match h.video.size_bytes {
                Some(sz) => videos.iter().position(|v| same(v) && v.size == Some(sz)).map(|i| (i, PairBy::NameAndSize)),
                // 有影片身分卻對不上：內容不一樣（例如重新轉檔過），不退回只比檔名
                None if h.video.id.is_none() => videos.iter().position(same).map(|i| (i, PairBy::Name)),
                None => None,
            }
        };
        let Some((vi, by)) = by_path.or_else(by_id).or_else(by_name) else {
            let size = h.video.size_bytes.map(|s| format!("，{:.1} MB", s as f64 / 1e6)).unwrap_or_default();
            return Err(format!(
                "骨架「{}」找不到對應的原片（表頭記的是「{}」{size}）。請把原片一起丟進來；重新轉檔、壓縮過的影片內容不同，配不起來",
                show(sp),
                name.as_deref().unwrap_or("沒有檔名")
            ));
        };
        if let Some(other) = taken[vi] {
            return Err(format!("骨架「{}」和「{}」都對到同一支影片「{}」：同一支影片只能有一份骨架", show(&skeletons[other].1), show(sp), videos[vi].name()));
        }
        taken[vi] = Some(si);
        out.push((vi, by));
    }
    Ok(out)
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    fn header(id: Option<&str>, name: Option<&str>, size: Option<u64>, audio: Option<&str>) -> Header {
        let mut h: Header = serde_json::from_str(r#"{"type":"header","schema":"bmcoach.perception/0.1","video":{"width":640,"height":360,"fps":30},"skeleton":"blazepose33"}"#).unwrap();
        h.video.id = id.map(Into::into);
        h.video.name = name.map(Into::into);
        h.video.size_bytes = size;
        h.audio = audio.map(Into::into);
        h
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("bm-pair-{name}-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn video(d: &Path, name: &str, seed: u8) -> VideoFile {
        let p = d.join(name);
        std::fs::write(&p, vec![seed; 4096]).unwrap();
        VideoFile::probe(&p)
    }

    #[test]
    fn colab_skeletons_find_their_videos_by_identity_in_any_order() {
        let d = tmp("id");
        let (a, b) = (video(&d, "a.mp4", 1), video(&d, "b.mp4", 2));
        // Colab 的輸出：表頭只寫檔名、聲音路徑在這台不存在；而且丟進來的順序跟影片相反
        let sb = (header(b.id.as_deref(), Some("renamed-b.mp4"), Some(4096), Some("/content/b.mp4")), d.join("b.perception.jsonl"));
        let sa = (header(a.id.as_deref(), Some("a.mp4"), Some(4096), Some("a.mp4")), d.join("x/a.perception.jsonl"));
        let got = pair_with_videos(&[sb, sa], &[a, b]).unwrap();
        assert_eq!(got, vec![(1, PairBy::Identity), (0, PairBy::Identity)]);
    }

    #[test]
    fn a_skeleton_made_on_this_computer_pairs_by_path() {
        let d = tmp("path");
        let a = video(&d, "a.mp4", 1);
        let s = (header(None, None, None, Some(a.path.to_str().unwrap())), d.join("cam1.perception.jsonl"));
        assert_eq!(pair_with_videos(&[s], &[a]).unwrap(), vec![(0, PairBy::Path)]);
    }

    #[test]
    fn counts_unknown_videos_and_duplicates_are_refused() {
        let d = tmp("bad");
        let (a, b) = (video(&d, "a.mp4", 1), video(&d, "b.mp4", 2));
        let sa = (header(a.id.as_deref(), Some("a.mp4"), Some(4096), None), d.join("a.perception.jsonl"));
        let e = pair_with_videos(&[sa.clone()], &[a.clone(), b.clone()]).unwrap_err();
        assert!(e.contains("有影片沒有對應的骨架"), "{e}");
        // 同名但內容不同（重新轉檔）：有影片身分就不退回只比檔名
        let other = (header(Some("ht1:0000"), Some("b.mp4"), None, None), d.join("b.perception.jsonl"));
        let e = pair_with_videos(&[sa.clone(), other], &[a.clone(), b.clone()]).unwrap_err();
        assert!(e.contains("找不到對應的原片"), "{e}");
        let e = pair_with_videos(&[sa.clone(), sa], &[a, b]).unwrap_err();
        assert!(e.contains("同一支影片"), "{e}");
    }

    #[test]
    fn old_skeletons_without_identity_fall_back_to_the_file_name() {
        let d = tmp("old");
        let a = video(&d, "match.mp4", 1);
        let s = (header(None, None, None, Some("C:\\Users\\x\\match.mp4")), d.join("cam1.perception.jsonl"));
        assert_eq!(pair_with_videos(&[s], &[a]).unwrap(), vec![(0, PairBy::Name)]);
    }
}

#[cfg(test)]
mod video_id_tests {
    use super::video_id;

    /// 跟 plugins/perception/test_perception.py 的 test_video_identity_matches_rust 用同一組資料、同一個答案
    #[test]
    fn same_answer_as_the_python_perception_plugin() {
        let d = std::env::temp_dir().join(format!("bm-video-id-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        for (size, want) in [
            (1000usize, "ht1:a63f975fb0e056fdd63f4a992ddc25672b9a3feb84ad41ed1cf9bec559ac19ea"),
            (3 * (1 << 20) + 123, "ht1:d03e57c2ec3552ad2ba985e5b284cd1f32bd08a6f6a5b43acefdf3ff7811685f"),
        ] {
            let data: Vec<u8> = (0..size).map(|i| ((i * 7 + 3) % 251) as u8).collect();
            let p = d.join(format!("v{size}.bin"));
            std::fs::write(&p, &data).unwrap();
            assert_eq!(video_id(&p).unwrap(), want, "大小 {size}");
            // 改檔名、搬資料夾：身分不變
            let q = d.join(format!("renamed-{size}.mp4"));
            std::fs::write(&q, &data).unwrap();
            assert_eq!(video_id(&q).unwrap(), want);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 開頭有 UTF-8 BOM 的 JSONL（記事本另存常見）：以前第 1 行就報 JSON 格式錯誤。
    #[test]
    fn bom_at_start_is_ignored() {
        let d = std::env::temp_dir().join(format!("bm-bom-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.jsonl");
        std::fs::write(&p, "\u{feff}{\"type\":\"frame\",\"t_us\":5}\n{\"type\":\"frame\",\"t_us\":6}\n").unwrap();
        let mut seen = Vec::new();
        scan_jsonl(&p, |no, s| {
            let pk: Peek = serde_json::from_str(s).map_err(|e| format!("第 {no} 行：{e}"))?;
            seen.push(pk.t_us);
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, vec![Some(5), Some(6)]);
    }

    #[test]
    fn parse_lines() {
        let h = r#"{"type":"header","schema":"bmcoach.perception/0.1","video":{"width":1920,"height":1080,"fps":60},"skeleton":"halpe26"}"#;
        let f = r#"{"type":"frame","t_us":16667,"persons":[{"track":1,"named":{"left_wrist":[1,2,0.9]}}],"shuttle":[5,6,0.8]}"#;
        let l = r#"{"type":"label","t_us":1000000,"track":1,"outcome":"good"}"#;
        assert!(matches!(serde_json::from_str::<Record>(h).unwrap(), Record::Header(_)));
        match serde_json::from_str::<Record>(f).unwrap() {
            Record::Frame(fr) => assert_eq!(fr.persons[0].named.as_ref().unwrap()["left_wrist"], [1.0, 2.0, 0.9]),
            _ => panic!(),
        }
        assert!(matches!(serde_json::from_str::<Record>(l).unwrap(), Record::Label(LabelRec { outcome: Outcome::Good, .. })));
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    #[test]
    fn schema_must_match_exactly() {
        assert!(check_schema("bmcoach.perception/0.1").is_ok());
        assert!(check_schema("bmcoach.perception/0.1-beta").is_err());
        assert!(check_schema("bmcoach.perception/9").is_err());
    }

    #[test]
    fn tracks_record_and_score() {
        let t = r#"{"type":"tracks","map":{"5":1,"9":1,"7":2}}"#;
        let Record::Tracks(m) = serde_json::from_str::<Record>(t).unwrap() else { panic!("不是 tracks") };
        assert_eq!(m.get(9), Some(1));
        assert_eq!(m.get(3), None);
        let f = r#"{"type":"frame","t_us":0,"persons":[{"track":5,"score":0.8}]}"#;
        let Record::Frame(fr) = serde_json::from_str::<Record>(f).unwrap() else { panic!("不是 frame") };
        assert_eq!(fr.persons[0].score, Some(0.8));
    }
}

#[cfg(test)]
mod null_tests {
    use super::*;

    #[test]
    fn null_keypoints_become_unseen() {
        let line = r#"{"type":"frame","t_us":0,"persons":[{"track":1,"kpts":[[1,2,0.9],[null,null,0],[3,4,null]]}]}"#;
        let Record::Frame(f) = serde_json::from_str::<Record>(line).unwrap() else { panic!("不是 frame") };
        let k = f.persons[0].kpts.as_ref().unwrap();
        assert_eq!(k[0], [1.0, 2.0, 0.9]);
        assert!(k[1][0].is_nan() && k[1][2] == 0.0);
        assert_eq!(k[2], [3.0, 4.0, 0.0]);
    }
}
