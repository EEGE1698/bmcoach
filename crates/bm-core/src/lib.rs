//! 羽球 AI 教練：核心資料模型與外掛協定。
//!
//! 核心刻意保持輕量：只依賴 serde／serde_json，不含任何數值大函式庫。
//! 所有功能都在外掛裡（獨立執行檔），主程式只讀外掛的說明檔、排程、彙整報告。
//!
//! 規格對照（《羽球教練系統_理想規格_v2》）：
//! - 三值量測「有、沒有、看不到」：[`obs`]（§0.3 第 10 條、§10.8）
//! - 證據等級與建議錯用風險：[`evidence`]（§10.5）
//! - 發現、修正紀錄：[`finding`]（§10.2、§10.9）
//! - 能力圖的訊號與需求：[`signal`]、[`plugin`]（§13.10）
//! - 感知資料合約：[`contract`]；外掛之間交換的檔案格式：[`files`]

pub mod catalog;
pub mod contract;
pub mod court;
pub mod evidence;
pub mod files;
pub mod finding;
pub mod math;
pub mod metrics;
pub mod obs;
pub mod plugin;
pub mod pose3d;
pub mod posestore;
pub mod project;
pub mod report;
pub mod sha256;
pub mod signal;
pub mod skeleton;
pub mod time;

pub use obs::{Coverage, Obs, SeenStats, Unseen};
pub use time::TimeUs;

/// 核心版本。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
