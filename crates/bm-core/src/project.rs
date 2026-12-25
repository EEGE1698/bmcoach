//! 專案資料夾。
//!
//! ```text
//! <專案>/
//!   project.json    來源清單（只記路徑，不複製、不改使用者的檔案）、我是誰、門檻
//!   signals.json    能力圖：目前有哪些訊號、品質、覆蓋率、誰產生的
//!   findings.json   發現與修正紀錄
//!   runs.json       每次執行的摘要
//!   jobs/           每次外掛執行的工作資料夾（job.json、產出、stdout/stderr、result.json）
//! ```

use crate::court::Handedness;
use crate::evidence::TierPolicy;
use serde::{Deserialize, Serialize};

pub const PROJECT_FILE: &str = "project.json";
pub const SIGNALS_FILE: &str = "signals.json";
pub const FINDINGS_FILE: &str = "findings.json";
pub const RUNS_FILE: &str = "runs.json";
pub const JOBS_DIR: &str = "jobs";
pub const SCHEMA: &str = "bmcoach.project/0.1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceRef {
    pub kind: String,
    pub path: String,
    #[serde(default)]
    pub note_zh: Option<String>,
}

/// 打哪一種。只影響比較基準與戰術建議，不影響量測。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Discipline {
    Ms,
    Ws,
    Md,
    Wd,
    Xd,
}

impl Discipline {
    pub const ALL: [Discipline; 5] = [Discipline::Ms, Discipline::Ws, Discipline::Md, Discipline::Wd, Discipline::Xd];

    pub fn code(self) -> &'static str {
        match self {
            Discipline::Ms => "ms",
            Discipline::Ws => "ws",
            Discipline::Md => "md",
            Discipline::Wd => "wd",
            Discipline::Xd => "xd",
        }
    }

    pub fn name_zh(self) -> &'static str {
        match self {
            Discipline::Ms => "男單",
            Discipline::Ws => "女單",
            Discipline::Md => "男雙",
            Discipline::Wd => "女雙",
            Discipline::Xd => "混雙",
        }
    }

    pub fn is_doubles(self) -> bool {
        matches!(self, Discipline::Md | Discipline::Wd | Discipline::Xd)
    }

    /// 代號（ms）或中文（男單）都收。
    pub fn parse(s: &str) -> Option<Discipline> {
        let s = s.trim();
        Self::ALL.into_iter().find(|d| d.code().eq_ignore_ascii_case(s) || d.name_zh() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub schema: String,
    pub sources: Vec<SourceRef>,
    #[serde(default)]
    pub me: Option<u32>,
    #[serde(default)]
    pub handedness: Handedness,
    #[serde(default)]
    pub policy: TierPolicy,
    /// 這個專案不執行的外掛。
    #[serde(default)]
    pub skip_plugins: Vec<String>,
    /// 顯示名稱（介面用）
    #[serde(default)]
    pub name: Option<String>,
    /// 建立時間（Unix 秒）
    #[serde(default)]
    pub created_unix: u64,
    /// 選的範本（想學的選手或基準）；沒選＝用預設基準
    #[serde(default)]
    pub template: Option<String>,
    /// 手動點的球場角點先不用（檔案保留，不刪）
    #[serde(default)]
    pub manual_court_off: bool,
    /// 這次要跑的分析（外掛編號）；沒設＝全部。需要的前置步驟會自動帶入
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<Vec<String>>,
    /// 封存：首頁清單先收起來（檔案、結果都還在，隨時可以取消封存）
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    /// 打哪一種（男單、女單、男雙、女雙、混雙）；沒選＝還不知道
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub discipline: Option<Discipline>,
}

impl ProjectFile {
    pub fn new(sources: Vec<SourceRef>, me: Option<u32>, handedness: Handedness) -> Self {
        ProjectFile {
            schema: SCHEMA.into(),
            sources,
            me,
            handedness,
            policy: TierPolicy::default(),
            skip_plugins: Vec::new(),
            name: None,
            created_unix: crate::time::unix_now(),
            template: None,
            manual_court_off: false,
            selected: None,
            archived: false,
            discipline: None,
        }
    }
}
