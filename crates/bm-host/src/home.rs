//! 資料夾位置：外掛、專案、上傳的檔案、設定。
//!
//! 順序：環境變數 `BMCOACH_HOME` → 主程式旁有 `portable.txt` 時用主程式旁的 `data/`
//! → 使用者家目錄下的 `bmcoach/`。

use bm_core::plugin::read_json;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Home {
    pub root: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    /// 外掛庫位置（catalog.json 的路徑或網址）
    #[serde(default)]
    pub repo: Option<String>,
    /// 測試用：限制下載速度（KB/s）
    #[serde(default)]
    pub throttle_kbps: Option<u64>,
    /// 單一上傳檔案的上限（MB），預設 20480（20 GB）
    #[serde(default)]
    pub upload_limit_mb: Option<u64>,
    /// 分析用系統的背景優先序（別的程式要用 CPU／磁碟時先讓給它們），預設開
    #[serde(default)]
    pub background_priority: Option<bool>,
    /// 分析時保留幾個核心不用，預設 1
    #[serde(default)]
    pub reserve_cores: Option<u32>,
    /// 外掛的寫入限制（Linux）與環境變數白名單，預設開；只有外掛因此跑不動時才關
    #[serde(default)]
    pub sandbox: Option<bool>,
    /// 外掛幾分鐘沒有任何進度就當成卡住，預設 30；0＝不限（外掛說明檔自己宣告的優先）
    #[serde(default)]
    pub stall_timeout_min: Option<u64>,
}

impl Settings {
    pub fn sandbox(&self) -> bool {
        self.sandbox.unwrap_or(true)
    }

    /// 無進度逾時：外掛宣告的優先，再來是設定，預設 30 分鐘；0＝不限
    pub fn stall_limit(&self, declared_s: Option<u64>) -> Option<std::time::Duration> {
        let s = declared_s.unwrap_or_else(|| self.stall_timeout_min.unwrap_or(30) * 60);
        (s > 0).then(|| std::time::Duration::from_secs(s))
    }

    pub fn background(&self) -> bool {
        self.background_priority.unwrap_or(true)
    }

    /// 分析可用的執行緒數：全部核心扣掉保留的，至少 1。
    pub fn analysis_threads(&self) -> usize {
        let all = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2);
        all.saturating_sub(self.reserve_cores.unwrap_or(1) as usize).max(1)
    }
}

impl Home {
    pub fn resolve() -> Home {
        if let Some(p) = std::env::var_os("BMCOACH_HOME") {
            return Home { root: PathBuf::from(p) };
        }
        if let Some(dir) = crate::registry::exe_dir() {
            if dir.join("portable.txt").is_file() {
                return Home { root: dir.join("data") };
            }
        }
        let user = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        match user {
            Some(h) => Home { root: Path::new(&h).join("bmcoach") },
            None => Home { root: PathBuf::from("bmcoach-data") },
        }
    }

    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    pub fn projects(&self) -> PathBuf {
        self.root.join("projects")
    }

    pub fn uploads(&self) -> PathBuf {
        self.root.join("uploads")
    }

    pub fn settings(&self) -> Settings {
        read_json(&self.root.join("settings.json")).unwrap_or_default()
    }

    pub fn ensure(&self) -> Result<(), String> {
        for d in [self.plugins(), self.projects(), self.uploads()] {
            std::fs::create_dir_all(&d).map_err(|e| format!("無法建立 {}：{e}", d.display()))?;
        }
        Ok(())
    }
}
