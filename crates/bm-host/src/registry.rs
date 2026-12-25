//! 外掛探索：只讀 `plugin.json`，不執行任何外掛。
//!
//! 搜尋順序：
//! 1. 環境變數 `BMCOACH_PLUGIN_PATH`（多個路徑用系統的路徑分隔符）
//! 2. 資料夾裡安裝的 `plugins/<id>@<版本>/`（安裝器裝在這裡）
//! 3. 主程式旁的 `plugins/`
//! 4. 開發模式：主程式在 `target/debug` 或 `target/release` 時，往上找原始碼的 `plugins/`
//!
//! 同一個外掛有多個版本時用最新版；舊版留著不刪。

use crate::home::Home;
use bm_core::catalog::version_cmp;
use bm_core::plugin::{read_json, Manifest, PluginKind, PluginStatus, MANIFEST_FILE, PROTOCOL};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Installed {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub entry: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Registry {
    pub plugins: Vec<Installed>,
    pub warnings: Vec<String>,
    pub searched: Vec<PathBuf>,
}

/// 怎麼啟動一個外掛：原生執行檔直接跑；Python 外掛用直譯器跑腳本。
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<std::ffi::OsString>,
    /// 說明檔宣告的：工作資料夾以外可以寫的家目錄子資料夾
    pub writes: Vec<String>,
    /// 說明檔宣告的無進度逾時（秒，0＝不限）
    pub stall_timeout_s: Option<u64>,
}

impl Launch {
    pub fn command(&self) -> std::process::Command {
        let mut c = std::process::Command::new(&self.program);
        c.args(&self.args);
        c
    }
}

/// Python 直譯器：環境變數 `BMCOACH_PYTHON` → 外掛專用環境 `<資料夾>/envs/<id>` → 系統的 python3／python。
pub fn python_for(plugin_id: &str) -> PathBuf {
    if let Some(p) = std::env::var_os("BMCOACH_PYTHON") {
        return PathBuf::from(p);
    }
    let env = Home::resolve().root.join("envs").join(plugin_id);
    for c in [env.join("bin").join("python3"), env.join("bin").join("python"), env.join("Scripts").join("python.exe")] {
        if c.is_file() {
            return c;
        }
    }
    PathBuf::from(if cfg!(windows) { "python" } else { "python3" })
}

impl Installed {
    pub fn launch(&self) -> Option<Launch> {
        let entry = self.entry.clone()?;
        match self.manifest.runtime.as_deref() {
            // -I：隔離模式，不讀 PYTHONPATH、使用者 site-packages，也不從目前資料夾載入模組
            // -X utf8：輸出與讀寫一律 UTF-8（Windows 預設是 cp1252，中文訊息會變成 \uXXXX 或直接當掉；
            //          -I 會忽略 PYTHONUTF8 環境變數，所以用命令列開）
            Some("python") => Some(Launch {
                program: python_for(&self.manifest.id),
                args: vec!["-I".into(), "-X".into(), "utf8".into(), entry.into_os_string()],
                writes: self.manifest.writes.clone(),
                stall_timeout_s: self.manifest.stall_timeout_s,
            }),
            _ => Some(Launch { program: entry, args: Vec::new(), writes: self.manifest.writes.clone(), stall_timeout_s: self.manifest.stall_timeout_s }),
        }
    }
}

impl Registry {
    pub fn find(&self, id: &str) -> Option<&Installed> {
        self.plugins.iter().find(|p| p.manifest.id == id)
    }

    pub fn analysis(&self) -> impl Iterator<Item = &Installed> {
        self.plugins.iter().filter(|p| p.manifest.kind == PluginKind::Analysis)
    }
}

pub fn search_dirs() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("BMCOACH_PLUGIN_PATH") {
        v.extend(std::env::split_paths(&p));
    }
    v.push(Home::resolve().plugins());
    if let Some(dir) = exe_dir() {
        v.push(dir.join("plugins"));
        let in_target = dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "target");
        if in_target {
            for anc in dir.ancestors().skip(2).take(3) {
                let p = anc.join("plugins");
                if p.join("import").join(MANIFEST_FILE).exists() {
                    v.push(p);
                    break;
                }
            }
        }
    }
    let mut seen = Vec::new();
    v.retain(|p| {
        let key = p.canonicalize().unwrap_or_else(|_| p.clone());
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    v
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf))
}

pub fn discover() -> Registry {
    let mut reg = Registry { searched: search_dirs(), ..Default::default() };
    let exe = exe_dir();
    for dir in reg.searched.clone() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut subdirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.join(MANIFEST_FILE).is_file()).collect();
        subdirs.sort();
        for pdir in subdirs {
            let mpath = pdir.join(MANIFEST_FILE);
            let m: Manifest = match read_json(&mpath) {
                Ok(m) => m,
                Err(e) => {
                    reg.warnings.push(e);
                    continue;
                }
            };
            if m.protocol != PROTOCOL {
                reg.warnings.push(format!("{}：協定版本 {} 不支援（主程式是 {PROTOCOL}）", mpath.display(), m.protocol));
                continue;
            }
            let entry = match (&m.status, &m.entry) {
                (PluginStatus::Ready, Some(e)) => resolve_entry(&pdir, e, exe.as_deref()),
                _ => None,
            };
            if let Some(i) = reg.plugins.iter().position(|p| p.manifest.id == m.id) {
                let old = &reg.plugins[i];
                // 新版優先；同版時已安裝且找得到執行檔的優先
                let newer = version_cmp(&m.version, &old.manifest.version) == std::cmp::Ordering::Greater;
                let fixes = old.entry.is_none() && entry.is_some() && version_cmp(&m.version, &old.manifest.version).is_ge();
                if newer || fixes {
                    reg.plugins[i] = Installed { manifest: m, dir: pdir, entry };
                }
                continue;
            }
            reg.plugins.push(Installed { manifest: m, dir: pdir, entry });
        }
    }
    for p in &reg.plugins {
        if p.manifest.status == PluginStatus::Ready && p.entry.is_none() {
            reg.warnings.push(format!("外掛「{}」找不到執行檔 {:?}（{}）", p.manifest.id, p.manifest.entry.as_deref().unwrap_or("（未填）"), p.dir.display()));
        }
    }
    reg.plugins.sort_by(|a, b| (a.manifest.stage, &a.manifest.id).cmp(&(b.manifest.stage, &b.manifest.id)));
    reg
}

fn resolve_entry(plugin_dir: &Path, entry: &str, exe_dir: Option<&Path>) -> Option<PathBuf> {
    let mut cands = vec![plugin_dir.join(entry), plugin_dir.join(format!("{entry}.exe"))];
    if let Some(d) = exe_dir {
        cands.push(d.join(entry));
        cands.push(d.join(format!("{entry}.exe")));
    }
    cands.into_iter().find(|p| p.is_file())
}
