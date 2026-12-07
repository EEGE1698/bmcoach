//! 能力圖的訊號（§13.10）：每種資料各自有品質與覆蓋率，一種失敗不影響其他。
//!
//! 訊號種類用字串，新外掛可以帶來新的種類，主程式不必重新編譯。

use crate::plugin::Requirement;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 常用的訊號種類。外掛也可以自訂。
pub mod kinds {
    // 使用者提供的來源
    pub const PERCEPTION_CONTRACT: &str = "perception_contract";
    pub const GB_OUTPUT: &str = "gb_output";
    pub const AUDIO_SOURCE: &str = "audio_source";
    pub const VIDEO: &str = "video";
    pub const IDENTITY: &str = "identity";
    // 匯入後
    pub const VIDEO_META: &str = "video_meta";
    pub const POSE2D: &str = "pose2d";
    pub const WRISTS2D: &str = "wrists2d";
    pub const COURT_CORNERS: &str = "court_corners";
    pub const SHUTTLE2D: &str = "shuttle2d";
    pub const OUTCOMES: &str = "outcomes";
    // 分析產出
    pub const COURT_MAP: &str = "court_map";
    pub const AUDIO_ONSETS: &str = "audio_onsets";
    pub const HITS: &str = "hits";
    pub const RECEIVES: &str = "receives";
    pub const SPLIT_STEPS: &str = "split_steps";
    pub const FIRST_STEPS: &str = "first_steps";
    pub const WHATIF: &str = "whatif";
    /// 球場骨架動畫資料（介面重播用）
    pub const COURT_ANIM: &str = "court_anim";
    /// 多機位：每支機位各自的骨架、球場角點、球、聲音（清單檔）
    pub const MULTICAM: &str = "multicam";
    /// 球拍關鍵點（2D，主機位）
    pub const RACKET2D: &str = "racket2d";
    /// 使用者手動點的球場角點
    pub const MANUAL_COURT: &str = "manual_court";
    /// 這次分析到目前為止各外掛回報的關鍵數字（主程式維護）
    pub const RUN_METRICS: &str = "run_metrics";
    // 規格內、需要更多資料或外掛
    pub const MULTIVIEW_CALIB: &str = "multiview_calib";
    pub const POSE3D: &str = "pose3d";
    pub const SHUTTLE3D: &str = "shuttle3d";
    pub const HIGH_FPS: &str = "high_fps";
    pub const RACKET: &str = "racket";
    pub const STROKE_TYPES: &str = "stroke_types";
    pub const TEMPLATES: &str = "templates";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalEntry {
    pub kind: String,
    /// 相對於專案資料夾的路徑，或絕對路徑（使用者的原始檔）。
    pub file: String,
    #[serde(default = "one")]
    pub quality: f64,
    #[serde(default = "one")]
    pub coverage: f64,
    #[serde(default)]
    pub n: u64,
    #[serde(default)]
    pub producer: String,
    #[serde(default)]
    pub note_zh: Option<String>,
    /// 這份資料裡面又引用的其他檔案（例：多機位清單列的各機位骨架、聲音）。快取鍵連這些檔案的內容一起算，
    /// 清單本身沒變、引用的檔案換了也會重跑。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<String>,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SignalIndex {
    pub entries: BTreeMap<String, SignalEntry>,
}

impl SignalIndex {
    pub fn get(&self, kind: &str) -> Option<&SignalEntry> {
        self.entries.get(kind)
    }

    pub fn set(&mut self, e: SignalEntry) {
        self.entries.insert(e.kind.clone(), e);
    }

    /// 檢查一項需求；不滿足時回傳原因（中文）。
    pub fn check(&self, req: &Requirement) -> Result<(), String> {
        match self.get(&req.kind) {
            None => Err(format!("缺少「{}」", req.kind)),
            Some(e) if e.quality < req.min_quality => {
                Err(format!("「{}」品質 {:.2} 低於需要的 {:.2}", req.kind, e.quality, req.min_quality))
            }
            Some(e) if e.coverage < req.min_coverage => {
                Err(format!("「{}」覆蓋率 {:.0}% 低於需要的 {:.0}%", req.kind, e.coverage * 100.0, req.min_coverage * 100.0))
            }
            Some(e) if e.n < req.min_n => Err(format!("「{}」只有 {} 筆，需要 {}", req.kind, e.n, req.min_n)),
            Some(_) => Ok(()),
        }
    }
}
