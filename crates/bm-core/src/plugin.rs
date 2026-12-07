//! 外掛協定 v1。
//!
//! 每個外掛是一個資料夾：`plugin.json`（說明檔）＋一個執行檔。主程式開啟時只讀說明檔，
//! 用到才啟動外掛。外掛之間只透過專案資料夾裡的檔案交換資料。
//!
//! 一次執行：
//! 1. 主程式寫 `<專案>/jobs/<編號>-<外掛>/job.json`
//! 2. 執行 `<外掛執行檔> --job <job.json>`
//! 3. 外掛把產出寫在同一個資料夾，最後寫 `result.json`
//!
//! 外掛崩潰只會讓它自己的結果標成失敗；用到它產出的下游外掛會被擋下並說明原因。

use crate::finding::Stage;
use crate::signal::SignalEntry;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

pub const PROTOCOL: u32 = 1;
pub const MANIFEST_FILE: &str = "plugin.json";
pub const JOB_FILE: &str = "job.json";
pub const RESULT_FILE: &str = "result.json";
/// 外掛執行中可以寫這個檔回報進度（主程式會轉給介面）。
pub const PROGRESS_FILE: &str = "progress.json";

/// 進度回報（0～1 與一句說明）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub frac: f64,
    #[serde(default)]
    pub message_zh: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    /// 參與能力圖排程的分析外掛
    Analysis,
    /// 工具（例：產生示範資料），由指令直接呼叫
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginStatus {
    Ready,
    /// 規格內、尚未實作：只有說明檔，用來告訴使用者裝了它能多看什麼
    Planned,
}

/// 預執行策略（輕量優先：預設不預執行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Warmup {
    #[default]
    None,
    /// 開啟程式後在背景先啟動（只給載入很慢的外掛用，例如姿態模型）
    Background,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Requirement {
    pub kind: String,
    #[serde(default)]
    pub min_quality: f64,
    #[serde(default)]
    pub min_coverage: f64,
    #[serde(default)]
    pub min_n: u64,
    /// 可選輸入：有就用，沒有也能跑。
    #[serde(default)]
    pub optional: bool,
    /// 同一個群組名稱的需求只要滿足其中一個（例：感知資料或 Good-Badminton 輸出）。
    #[serde(default)]
    pub any_of: Option<String>,
    /// 缺這項時給使用者的提示（解鎖清單用）。
    #[serde(default)]
    pub hint_zh: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub protocol: u32,
    pub id: String,
    pub version: String,
    pub title_zh: String,
    #[serde(default)]
    pub description_zh: String,
    pub kind: PluginKind,
    pub status: PluginStatus,
    pub stage: Stage,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub requires: Vec<Requirement>,
    #[serde(default)]
    pub produces: Vec<String>,
    #[serde(default)]
    pub warmup: Warmup,
    /// 執行環境：不填＝原生執行檔；`python`＝用 Python 執行 `entry`（主程式會找合適的直譯器）
    #[serde(default)]
    pub runtime: Option<String>,
    /// 等其他可以跑的外掛都跑完才跑（例：彙整型的範本比對、動畫）
    #[serde(default)]
    pub run_last: bool,
    /// 第一次跑時要下載的東西（勾選分析時顯示大小；沒勾就不會下載）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub downloads: Vec<Download>,
    /// 工作資料夾以外要寫的地方：本程式家目錄底下的子資料夾（例：`models`、`envs/perception`）。
    /// Linux 上沒宣告的地方一律寫不進去。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
    /// 幾秒沒有任何進度（進度檔、輸出記錄都沒變）就當成卡住、結束它；0＝不限。沒寫就用設定的預設（30 分鐘）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stall_timeout_s: Option<u64>,
}

/// 外掛第一次執行時要下載的東西。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Download {
    pub what_zh: String,
    pub size_mb: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub protocol: u32,
    pub plugin: String,
    pub project_dir: String,
    pub out_dir: String,
    /// 這次可用的輸入（必要的＋有提供的可選輸入），檔案路徑已是絕對路徑。
    pub inputs: BTreeMap<String, SignalEntry>,
    #[serde(default)]
    pub params: serde_json::Value,
}

impl Job {
    pub fn input(&self, kind: &str) -> Option<&SignalEntry> {
        self.inputs.get(kind)
    }

    pub fn input_path(&self, kind: &str) -> Option<PathBuf> {
        self.input(kind).map(|e| resolve(Path::new(&self.project_dir), &e.file))
    }

    pub fn require_path(&self, kind: &str) -> Result<PathBuf, String> {
        self.input_path(kind).ok_or_else(|| format!("缺少輸入「{kind}」"))
    }

    pub fn out(&self, name: &str) -> PathBuf {
        Path::new(&self.out_dir).join(name)
    }

    pub fn param_f64(&self, key: &str, default: f64) -> f64 {
        self.params.get(key).and_then(|v| v.as_f64()).unwrap_or(default)
    }

    pub fn param_u64(&self, key: &str, default: u64) -> u64 {
        self.params.get(key).and_then(|v| v.as_u64()).unwrap_or(default)
    }

    /// 回報進度；失敗也不影響分析（只是介面看不到進度）。
    pub fn progress(&self, frac: f64, message_zh: impl Into<String>) {
        let p = Progress { frac: frac.clamp(0.0, 1.0), message_zh: message_zh.into() };
        let _ = write_json(&self.out(PROGRESS_FILE), &p);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Produced {
    pub kind: String,
    /// 相對於 job 資料夾的檔名。
    pub file: String,
    pub quality: f64,
    pub coverage: f64,
    pub n: u64,
    #[serde(default)]
    pub note_zh: Option<String>,
    /// 這個檔案裡引用的其他檔案（絕對路徑，或相對於 job 資料夾）；快取會連它們的內容一起比對。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultStatus {
    Ok,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginResult {
    pub protocol: u32,
    pub status: ResultStatus,
    #[serde(default)]
    pub produced: Vec<Produced>,
    /// 發現檔（`Vec<Finding>` 的 JSON），相對於 job 資料夾。
    #[serde(default)]
    pub findings_file: Option<String>,
    #[serde(default)]
    pub messages_zh: Vec<String>,
    #[serde(default)]
    pub error_zh: Option<String>,
    /// 長期追蹤用的關鍵數字（例：`footwork.split_rate`＝0.5）
    #[serde(default)]
    pub metrics: BTreeMap<String, f64>,
    /// 這次缺資料、沒辦法重新判斷的發現編號：不算推翻，主程式標成「過期」
    /// （例：範本比對這次少了步法的數字，不能說「都在範圍內」）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unverifiable: Vec<String>,
}

impl PluginResult {
    pub fn ok() -> Self {
        PluginResult {
            protocol: PROTOCOL,
            status: ResultStatus::Ok,
            produced: Vec::new(),
            findings_file: None,
            messages_zh: Vec::new(),
            error_zh: None,
            metrics: BTreeMap::new(),
            unverifiable: Vec::new(),
        }
    }

    pub fn failed(msg: String) -> Self {
        PluginResult { status: ResultStatus::Failed, error_zh: Some(msg), ..PluginResult::ok() }
    }

    pub fn produce(mut self, kind: &str, file: &str, quality: f64, coverage: f64, n: u64) -> Self {
        self.produced.push(Produced { kind: kind.into(), file: file.into(), quality, coverage, n, note_zh: None, deps: Vec::new() });
        self
    }

    /// 跟 `produce` 一樣，另外列出檔案裡引用的其他檔案
    pub fn produce_with_deps(mut self, kind: &str, file: &str, quality: f64, coverage: f64, n: u64, deps: Vec<String>) -> Self {
        self.produced.push(Produced { kind: kind.into(), file: file.into(), quality, coverage, n, note_zh: None, deps });
        self
    }

    pub fn message(mut self, m: impl Into<String>) -> Self {
        self.messages_zh.push(m.into());
        self
    }

    pub fn metric(mut self, key: &str, v: f64) -> Self {
        if v.is_finite() {
            self.metrics.insert(key.into(), v);
        }
        self
    }
}

/// 相對路徑以專案資料夾為準；絕對路徑原樣。
pub fn resolve(project_dir: &Path, file: &str) -> PathBuf {
    let p = Path::new(file);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        project_dir.join(p)
    }
}

/// 讀 JSON。本檔存在卻讀不懂（寫到一半、當機留下半個檔）時，改讀 `write_json_safe` 留的副本。
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    match read_json_once(path) {
        Ok(v) => Ok(v),
        Err(e) => {
            let copy = copy_path(path);
            if path.exists() && copy.is_file() {
                if let Ok(v) = read_json_once(&copy) {
                    return Ok(v);
                }
            }
            Err(e)
        }
    }
}

fn read_json_once<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let f = File::open(path).map_err(|e| format!("讀不到 {}：{e}", path.display()))?;
    // 共用鎖：`write_json_safe` 正在寫這個檔就等它寫完，不會讀到前段舊、後段新。
    // 檔案系統不支援鎖（例如部分網路磁碟）就照舊直接讀。
    let _ = f.lock_shared();
    serde_json::from_reader(BufReader::new(&f)).map_err(|e| format!("{} 格式錯誤：{e}", path.display()))
}

/// `findings.json` → `findings.json.copy`
pub fn copy_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".copy");
    path.with_file_name(name)
}

/// 專案與設定的狀態檔用這個寫：先把完整內容寫進旁邊的副本並確定落到磁碟，再覆寫本檔。
/// 不能用改名換檔（不刪檔原則），覆寫的那一瞬間本檔可能只有一半——這時 `read_json` 會讀副本，
/// 當機也一樣：任何時候至少有一份是完整的。
pub fn write_json_safe<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let mut bytes = serde_json::to_vec_pretty(v).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    bytes.push(b'\n');
    let put = |p: &Path, sync: bool| -> Result<(), String> {
        // 先拿獨占鎖、再清空重寫：同時在讀的人（共用鎖）會等，不會讀到拼接的內容。
        // 不改名、不刪檔（沒有刪除鍵原則），所以用鎖而不是「寫暫存檔再改名」。
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(p).map_err(|e| format!("無法建立 {}：{e}", p.display()))?;
        let _ = f.lock(); // 不支援鎖的檔案系統照舊寫
        f.set_len(0).map_err(|e| format!("寫入 {} 失敗：{e}", p.display()))?;
        f.write_all(&bytes).map_err(|e| format!("寫入 {} 失敗：{e}", p.display()))?;
        if sync {
            f.sync_all().map_err(|e| format!("寫入 {} 失敗：{e}", p.display()))?;
        }
        Ok(())
    };
    put(&copy_path(path), true)?;
    put(path, false)
}

/// 只用來寫系統自己產生的檔案（專案資料夾、job 資料夾）；從不寫使用者的原始檔。
pub fn write_json<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let f = File::create(path).map_err(|e| format!("無法建立 {}：{e}", path.display()))?;
    let mut w = BufWriter::new(f);
    serde_json::to_writer_pretty(&mut w, v).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    w.write_all(b"\n").map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    Ok(())
}

/// 精簡格式（不換行），給大檔用（例：動畫資料）。
pub fn write_json_compact<T: Serialize>(path: &Path, v: &T) -> Result<(), String> {
    let f = File::create(path).map_err(|e| format!("無法建立 {}：{e}", path.display()))?;
    let mut w = BufWriter::new(f);
    serde_json::to_writer(&mut w, v).map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    w.flush().map_err(|e| format!("寫入 {} 失敗：{e}", path.display()))?;
    Ok(())
}

/// 外掛的 `main`：解析 `--job`、執行、寫 `result.json`、以結束碼回報成敗。
///
/// ```no_run
/// fn main() {
///     bm_core::plugin::plugin_main(|job| Ok(bm_core::plugin::PluginResult::ok()));
/// }
/// ```
pub fn plugin_main<F>(run: F) -> !
where
    F: FnOnce(&Job) -> Result<PluginResult, String>,
{
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--warmup") {
        // 預執行：主程式開啟時可能在背景呼叫，用來先載入慢的資源。一般外掛不需要，直接結束。
        std::process::exit(0);
    }
    let job_path = match args.iter().position(|a| a == "--job").and_then(|i| args.get(i + 1)) {
        Some(p) => PathBuf::from(p),
        None => {
            eprintln!("用法：{} --job <job.json>", args.first().map(String::as_str).unwrap_or("外掛"));
            std::process::exit(2);
        }
    };
    let job: Job = match read_json(&job_path) {
        Ok(j) => j,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let result = if job.protocol != PROTOCOL {
        PluginResult::failed(format!("協定版本不符：外掛是 {PROTOCOL}，主程式是 {}", job.protocol))
    } else {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&job))) {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => PluginResult::failed(e),
            Err(_) => PluginResult::failed("外掛內部錯誤（panic），詳見 stderr.log".to_string()),
        }
    };
    let ok = result.status == ResultStatus::Ok;
    if let Err(e) = write_json(&Path::new(&job.out_dir).join(RESULT_FILE), &result) {
        eprintln!("{e}");
        std::process::exit(3);
    }
    std::process::exit(if ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn torn_state_file_is_read_from_its_copy() {
        let d = std::env::temp_dir().join(format!("bm-safe-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("runs.json");
        write_json_safe(&p, &vec![1, 2, 3]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&p).unwrap(), vec![1, 2, 3]);
        // 覆寫到一半被讀（或當機）：本檔是半個或空的 → 讀副本
        std::fs::write(&p, b"[1, 2").unwrap();
        assert_eq!(read_json::<Vec<i32>>(&p).unwrap(), vec![1, 2, 3]);
        std::fs::write(&p, b"").unwrap();
        assert_eq!(read_json::<Vec<i32>>(&p).unwrap(), vec![1, 2, 3]);
        write_json_safe(&p, &vec![4]).unwrap();
        assert_eq!(read_json::<Vec<i32>>(&p).unwrap(), vec![4]);
        // 本檔被使用者移走：不從副本復活
        let gone = d.join("gone.json");
        std::fs::write(copy_path(&gone), b"[9]").unwrap();
        assert!(read_json::<Vec<i32>>(&gone).is_err());
        // 兩份都壞：報錯，不默默給空的
        std::fs::write(&p, b"{").unwrap();
        std::fs::write(copy_path(&p), b"[").unwrap();
        assert!(read_json::<Vec<i32>>(&p).is_err());
    }

    /// 讀的人讀到一半、寫的人清空重寫：前段舊、後段新拼起來仍是合法 JSON（例：run 1 → 2 長度一樣），
    /// 讀到的紀錄會自相矛盾（發現紀錄就會變成「這次一項都沒確認」）。寫的時候要讓讀的人等。
    #[test]
    fn a_reader_never_gets_half_old_half_new() {
        #[derive(Serialize, Deserialize)]
        struct Rec {
            a: u32,
            pad: String,
            b: u32,
        }
        let d = std::env::temp_dir().join(format!("bm-splice-{}-{}", std::process::id(), crate::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("status.json");
        let pad = "x".repeat(64 * 1024); // 比讀取緩衝（8 KB）大很多，一次讀不完
        write_json_safe(&p, &Rec { a: 1, pad: pad.clone(), b: 1 }).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (p, stop) = (p.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut n = 1;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    n = 3 - n; // 1、2 交替：長度一樣
                    write_json_safe(&p, &Rec { a: n, pad: pad.clone(), b: n }).unwrap();
                }
            })
        };
        let t0 = std::time::Instant::now();
        let mut mixed = 0;
        while t0.elapsed() < std::time::Duration::from_millis(1500) {
            if let Ok(r) = read_json::<Rec>(&p) {
                if r.a != r.b {
                    mixed += 1;
                }
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        writer.join().unwrap();
        assert_eq!(mixed, 0, "讀到前後不一致的內容 {mixed} 次");
    }
}
