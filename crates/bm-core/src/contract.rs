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
