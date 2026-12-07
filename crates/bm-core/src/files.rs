//! 外掛之間交換的檔案格式。放在核心，讓每個外掛都能讀，不必互相依賴。

use crate::contract::LabelRec;
use crate::court::{Handedness, Side};
use crate::math::{M3, V2, V3};
use crate::obs::Obs;
use crate::time::TimeUs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoMetaFile {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub n_frames: u64,
    pub duration_s: f64,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IdentityFile {
    pub me: u32,
    #[serde(default)]
    pub handedness: Handedness,
}

/// 四外角（近左、近右、遠右、遠左）與其他已知點的像素座標。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CourtCornersFile {
    pub corners_px: [V2; 4],
    #[serde(default)]
    pub extra: BTreeMap<String, V2>,
    #[serde(default)]
    pub conf: Option<f64>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraSummary {
    pub f_px: f64,
    pub center_m: V3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CourtMapFile {
    pub h_court_to_image: M3,
    pub h_image_to_court: M3,
    pub rmse_px: f64,
    pub n_points: usize,
    /// 只有四個角點時剛好決定單應，無法驗算誤差。
    pub verifiable: bool,
    #[serde(default)]
    pub camera: Option<CameraSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shuttle2dFile {
    pub t_us: Vec<TimeUs>,
    pub px: Vec<V2>,
    pub conf: Vec<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OutcomesFile {
    pub labels: Vec<LabelRec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnsetRec {
    pub t_us: TimeUs,
    pub strength: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnsetsFile {
    pub sample_rate: u32,
    pub duration_s: f64,
    pub onsets: Vec<OnsetRec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitRec {
    pub t_us: TimeUs,
    pub hitter: Option<u32>,
    pub conf: f64,
    pub audio: bool,
    pub wrist: bool,
    #[serde(default)]
    pub suspicious: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitsFile {
    pub hits: Vec<HitRec>,
    /// 只有聲音、沒有揮拍的候選（多半是隔壁場）
    pub rejected_audio_only: u32,
    /// 每個人在哪個半場（key 為 track id）
    pub sides: BTreeMap<String, Side>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReceiveRec {
    pub idx: u32,
    pub opp_hit_t: TimeUs,
    pub my_hit_t: Option<TimeUs>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReceivesFile {
    pub me: u32,
    pub receives: Vec<ReceiveRec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SplitStepInfo {
    pub takeoff_t: TimeUs,
    pub landing_t: TimeUs,
    /// 落地時間相對對手擊球（秒，正＝之後）
    pub landing_rel_s: f64,
    /// 跳起高度（身高比例）
    pub amp_body: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitStepRec {
    pub idx: u32,
    pub opp_hit_t: TimeUs,
    pub my_hit_t: Option<TimeUs>,
    /// 有（含時機）／沒有／看不到
    pub split: Obs<Option<SplitStepInfo>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SplitStepsFile {
    pub me: u32,
    pub items: Vec<SplitStepRec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FirstStepInfo {
    pub start_t: TimeUs,
    pub delay_s: f64,
    /// true：用球場座標（公尺）判斷；false：用畫面像素÷身高
    pub court_units: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FirstStepRec {
    pub idx: u32,
    pub opp_hit_t: TimeUs,
    pub my_hit_t: Option<TimeUs>,
    /// 有（含延遲）／沒有移動／看不到
    pub first: Obs<Option<FirstStepInfo>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FirstStepsFile {
    pub me: u32,
    pub items: Vec<FirstStepRec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Shuttle3dSegment {
    pub t_us: Vec<TimeUs>,
    pub xyz: Vec<V3>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shuttle3dFile {
    pub segments: Vec<Shuttle3dSegment>,
}

// ── 多機位 ──────────────────────────────────────

/// 一支機位匯入後的檔案（絕對路徑）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CamEntry {
    pub camera_id: u32,
    /// 原始感知資料檔
    pub source: String,
    pub pose2d: String,
    pub video_meta: String,
    #[serde(default)]
    pub court_corners: Option<String>,
    #[serde(default)]
    pub shuttle2d: Option<String>,
    #[serde(default)]
    pub racket2d: Option<String>,
    /// 這支機位的聲音（WAV 或影片）
    #[serde(default)]
    pub audio: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MulticamFile {
    pub cameras: Vec<CamEntry>,
}

/// 一支機位的校正結果。`time_ref = time_scale · time_cam + time_shift_us`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraCalib {
    pub camera_id: u32,
    pub width: u32,
    pub height: u32,
    pub f: f64,
    pub cx: f64,
    pub cy: f64,
    pub r: M3,
    pub t: V3,
    pub center_m: V3,
    pub reproj_rmse_px: f64,
    pub time_scale: f64,
    pub time_shift_us: f64,
    pub sync_confidence: f64,
    /// reference／audio／motion／none
    pub sync_method: String,
}

impl CameraCalib {
    pub fn to_ref(&self, t_cam: TimeUs) -> f64 {
        self.time_scale * t_cam as f64 + self.time_shift_us
    }

    pub fn from_ref(&self, t_ref: f64) -> f64 {
        (t_ref - self.time_shift_us) / self.time_scale
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiviewCalibFile {
    pub reference: u32,
    pub cameras: Vec<CameraCalib>,
}

// ── 球拍 ──────────────────────────────────────

/// 球拍 5 點的順序。
pub const RACKET_POINTS_ZH: [&str; 5] = ["握柄尾", "拍喉", "拍頭頂", "拍框左", "拍框右"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RacketFrame {
    pub t_us: TimeUs,
    pub track: u32,
    /// 每點 [x, y, 信心]；看不到的點信心為 0
    pub pts: [[f64; 3]; 5],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Racket2dFile {
    pub frames: Vec<RacketFrame>,
}

// ── 球種 ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeRec {
    pub t_us: TimeUs,
    pub hitter: Option<u32>,
    /// smash／clear／drop／lift／net／drive／push／unknown
    pub stroke: String,
    pub label_zh: String,
    /// forehand／backhand
    #[serde(default)]
    pub hand: Option<String>,
    #[serde(default)]
    pub overhead: Option<bool>,
    /// 擊球位置（球場座標，公尺）
    #[serde(default)]
    pub from_court: Option<V2>,
    #[serde(default)]
    pub from_zone_zh: Option<String>,
    /// 落點（球場座標，公尺）
    #[serde(default)]
    pub land_court: Option<V2>,
    #[serde(default)]
    pub land_zone_zh: Option<String>,
    pub conf: f64,
    /// 3d／2d
    pub method: String,
    /// 3D 擬合的初速（m/s）、出手仰角（度）、擊球高度（m）
    #[serde(default)]
    pub speed_mps: Option<f64>,
    #[serde(default)]
    pub elev_deg: Option<f64>,
    #[serde(default)]
    pub contact_h_m: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StrokeTypesFile {
    pub me: Option<u32>,
    pub strokes: Vec<StrokeRec>,
}

// ── 範本 ──────────────────────────────────────

pub const TEMPLATE_SCHEMA: &str = "bmcoach.template/1";

/// 一個指標的範本帶：平均與合理範圍。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricBand {
    pub mean: f64,
    pub lo: f64,
    pub hi: f64,
    /// 樣本數（從影片建的範本才有）
    #[serde(default)]
    pub n: u32,
    /// 出處或依據
    #[serde(default)]
    pub source_zh: Option<String>,
    /// lower（越低越好，只有高於 hi 算差距）／higher（越高越好）／band（要在範圍內）
    #[serde(default)]
    pub better: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateFile {
    pub schema: String,
    pub id: String,
    pub name_zh: String,
    /// baseline（基準）／player（從比賽影片建的選手範本）
    pub kind: String,
    #[serde(default)]
    pub description_zh: String,
    #[serde(default)]
    pub handedness: Option<Handedness>,
    /// 指標名稱見各外掛回報的 metrics（例：footwork.first_step_s）
    pub metrics: BTreeMap<String, MetricBand>,
    #[serde(default)]
    pub traits_zh: Vec<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub created_unix: u64,
}
