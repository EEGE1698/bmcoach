//! 安裝器：從外掛庫（本機資料夾或 https）下載外掛、驗證 SHA-256、裝到 `plugins/<id>@<版本>/`。
//!
//! - 先在記憶體裡驗證完整才寫檔，驗證失敗什麼都不寫
//! - `plugin.json` 最後寫：中途斷掉時，主程式不會把沒裝完的外掛當成已安裝
//! - 新版裝在新資料夾，舊版不覆蓋、不刪除
//! - https 用系統內建的 curl（Windows 10 以上、macOS、Linux 都有），主程式不必內建 TLS

use crate::home::Home;
use crate::registry::exe_dir;
use bm_core::catalog::{Catalog, CatalogFile, CatalogPlugin, CATALOG_FILE, SCHEMA};
use bm_core::plugin::MANIFEST_FILE;
use bm_core::sha256::{hex, Sha256};
use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// 外掛庫位置：設定檔 → 環境變數 `BMCOACH_REPO` → 主程式旁的 `repo/`。
pub fn repo_location(home: &Home) -> Option<String> {
    let loc = home.settings().repo.or_else(|| std::env::var("BMCOACH_REPO").ok()).or_else(|| {
        let p = exe_dir()?.join("repo").join(CATALOG_FILE);
        p.is_file().then(|| p.to_string_lossy().into_owned())
    })?;
    if is_url(&loc) || loc.ends_with(".json") {
        Some(loc)
    } else {
        Some(Path::new(&loc).join(CATALOG_FILE).to_string_lossy().into_owned())
    }
}

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// 只接受 https；http 只限本機（開發測試用），其他 http 可能在路上被換掉。
fn check_url(s: &str) -> Result<(), String> {
    if s.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = s.strip_prefix("http://") {
        // IPv6 的主機要連中括號一起取（`[::1]:8080`），不能用冒號切
        let host = match rest.find(']') {
            Some(i) if rest.starts_with('[') && matches!(rest[i + 1..].chars().next(), None | Some(':' | '/')) => &rest[..=i],
            Some(_) if rest.starts_with('[') => "",
            _ => rest.split(['/', ':']).next().unwrap_or(""),
        };
        if host == "127.0.0.1" || host == "localhost" || host == "[::1]" {
            return Ok(());
        }
        return Err(format!("外掛庫只接受 https 網址（{s} 是 http，下載內容可能被竄改）"));
    }
    Ok(())
}

pub use bm_core::catalog::check_id_version;

/// `rel` 相對於 catalog.json 的位置。
pub fn join_location(catalog: &str, rel: &str) -> String {
    if is_url(rel) {
        return rel.to_string();
    }
    if is_url(catalog) {
        let base = catalog.rsplit_once('/').map(|(b, _)| b).unwrap_or(catalog);
        return format!("{base}/{rel}");
    }
    let base = Path::new(catalog).parent().unwrap_or(Path::new("."));
    base.join(rel).to_string_lossy().into_owned()
}

/// 讀取整個檔案到記憶體；每讀一段就回報累計位元組數。
pub fn fetch(loc: &str, throttle_kbps: Option<u64>, on_bytes: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
    let mut child = None;
    let mut reader: Box<dyn Read> = if is_url(loc) {
        check_url(loc)?;
        // 轉址也只准 https（不會被導去 http 或本機檔案）
        let proto: &[&str] = if loc.starts_with("https://") { &["--proto", "=https", "--proto-redir", "=https"] } else { &["--proto", "=http", "--max-redirs", "0"] };
        let mut c = Command::new("curl")
            .args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "--max-time", "3600"])
            .args(proto)
            .arg("--")
            .arg(loc)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("無法啟動 curl 下載（{e}）；可以改用本機外掛庫"))?;
        let out = c.stdout.take().ok_or("curl 沒有輸出")?;
        child = Some(c);
        Box::new(out)
    } else {
        Box::new(std::fs::File::open(loc).map_err(|e| format!("讀不到 {loc}：{e}"))?)
    };
    let mut data = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("下載 {loc} 中斷：{e}"))?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&buf[..n]);
        on_bytes(data.len() as u64);
        if let Some(k) = throttle_kbps.filter(|k| *k > 0) {
            std::thread::sleep(Duration::from_secs_f64(n as f64 / (k as f64 * 1024.0)));
        }
    }
    if let Some(mut c) = child {
        let st = c.wait().map_err(|e| format!("下載 {loc} 失敗：{e}"))?;
        if !st.success() {
            return Err(format!("下載 {loc} 失敗（網路、網址錯誤或伺服器拒絕；curl 代碼 {}）", st.code().unwrap_or(-1)));
        }
    }
    if data.is_empty() && is_url(loc) {
        return Err(format!("下載 {loc} 失敗（網路或網址錯誤）"));
    }
    Ok(data)
}

pub fn load_catalog(loc: &str) -> Result<Catalog, String> {
    let data = fetch(loc, None, &mut |_| {})?;
    let c: Catalog = serde_json::from_slice(&data).map_err(|e| format!("外掛目錄格式錯誤：{e}"))?;
    if c.schema != SCHEMA {
        return Err(format!("外掛目錄版本 {} 不支援（需要 {SCHEMA}）", c.schema));
    }
    // 目錄裡任何一個編號、版本或檔案路徑不安全，整份目錄都不用（可能被竄改）
    for p in &c.plugins {
        check_id_version(&p.id, &p.version)?;
        for f in &p.files {
            safe_rel(&f.path)?;
            if is_url(&f.url) {
                check_url(&f.url)?;
            }
        }
    }
    Ok(c)
}

/// 安裝路徑只能是外掛資料夾裡的相對路徑。
fn safe_rel(path: &str) -> Result<PathBuf, String> {
    let p = Path::new(path);
    if path.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("外掛目錄裡有不安全的路徑：{path}"));
    }
    Ok(p.to_path_buf())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemState {
    Queued,
    Downloading,
    Installed,
    AlreadyInstalled,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallItem {
    pub id: String,
    pub version: String,
    pub title_zh: String,
    pub planned: bool,
    pub state: ItemState,
    pub done: u64,
    pub total: u64,
    pub message_zh: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InstallStatus {
    pub running: bool,
    pub items: Vec<InstallItem>,
    pub finished_unix: u64,
}

impl InstallStatus {
    pub fn item_mut(&mut self, id: &str) -> Option<&mut InstallItem> {
        self.items.iter_mut().find(|i| i.id == id)
    }
}

/// 已經裝好＝每個檔案都在、大小和 SHA-256 都對（只看大小的話，被改過或壞掉的檔案會被當成裝好）。
fn already_installed(dir: &Path, p: &CatalogPlugin) -> bool {
    dir.join(MANIFEST_FILE).is_file()
        && p.files.iter().all(|f| {
            let Ok(rel) = safe_rel(&f.path) else { return false };
            match std::fs::read(dir.join(rel)) {
                Ok(data) => data.len() as u64 == f.size && bm_core::sha256::sha256_hex(&data).eq_ignore_ascii_case(&f.sha256),
                Err(_) => false,
            }
        })
}

fn write_new_or_same(path: &Path, data: &[u8], executable: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("無法建立 {}：{e}", parent.display()))?;
    }
    // 只寫進安裝器自己建立的版本資料夾；同名檔案只會是上次沒裝完的同一個檔案
    let mut f = std::fs::File::create(path).map_err(|e| format!("無法寫入 {}：{e}", path.display()))?;
    f.write_all(data).map_err(|e| format!("無法寫入 {}：{e}", path.display()))?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let _ = executable;
    Ok(())
}

/// 安裝一個外掛。回傳 `Ok(true)`＝新裝、`Ok(false)`＝本來就裝好了。
pub fn install_one(
    p: &CatalogPlugin,
    catalog_loc: &str,
    plugins_dir: &Path,
    throttle_kbps: Option<u64>,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<bool, String> {
    check_id_version(&p.id, &p.version)?;
    // 沒有說明檔的外掛裝了也不會出現（主程式靠 plugin.json 認外掛），不能當成安裝成功
    if !p.files.iter().any(|f| f.path == bm_core::plugin::MANIFEST_FILE) {
        return Err(format!("外掛庫裡的「{}」缺少 {}，無法安裝", p.id, bm_core::plugin::MANIFEST_FILE));
    }
    let name = p.install_dir_name();
    let dir = plugins_dir.join(&name);
    // 再確認一次：目的地一定是外掛資料夾底下的一層
    if Path::new(&name).components().count() != 1 || !matches!(Path::new(&name).components().next(), Some(Component::Normal(_))) || dir.parent() != Some(plugins_dir) {
        return Err(format!("安裝位置不安全：{name}"));
    }
    if already_installed(&dir, p) {
        return Ok(false);
    }
    let total = p.size();
    let mut files: Vec<&CatalogFile> = p.files.iter().collect();
    files.sort_by_key(|f| f.path == MANIFEST_FILE);
    let mut verified: Vec<(PathBuf, Vec<u8>, bool)> = Vec::new();
    let mut base = 0u64;
    for f in files {
        let rel = safe_rel(&f.path)?;
        let loc = join_location(catalog_loc, &f.url);
        let data = fetch(&loc, throttle_kbps, &mut |n| on_progress(base + n.min(f.size), total))?;
        if data.len() as u64 != f.size {
            return Err(format!("{} 大小不符（{} ≠ {}），可能下載不完整", f.path, data.len(), f.size));
        }
        let mut h = Sha256::new();
        h.update(&data);
        let got = hex(&h.finish());
        if !got.eq_ignore_ascii_case(&f.sha256) {
            return Err(format!("{} 驗證失敗（SHA-256 不符），可能下載不完整或被竄改；沒有寫入任何檔案", f.path));
        }
        base += f.size;
        verified.push((dir.join(rel), data, f.executable));
    }
    for (path, data, exec) in &verified {
        write_new_or_same(path, data, *exec)?;
    }
    on_progress(total, total);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::catalog::CatalogFile;
    use bm_core::finding::Stage;
    use bm_core::plugin::{PluginKind, PluginStatus};
    use bm_core::sha256::sha256_hex;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bmcoach-test-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn plugin(files: Vec<CatalogFile>) -> CatalogPlugin {
        CatalogPlugin {
            id: "demo".into(),
            version: "0.1.0".into(),
            title_zh: "demo".into(),
            description_zh: String::new(),
            kind: PluginKind::Analysis,
            status: PluginStatus::Ready,
            stage: Stage::Initial,
            group: "core".into(),
            required: true,
            recommended: true,
            depends: vec![],
            files,
        }
    }

    #[test]
    fn installs_verifies_and_rejects_tampering() {
        let repo = tmp("repo");
        let dest = tmp("dest");
        std::fs::create_dir_all(repo.join("demo@0.1.0")).unwrap();
        let exe = b"#!/bin/sh\necho hi\n".to_vec();
        let man = br#"{"id":"demo"}"#.to_vec();
        std::fs::write(repo.join("demo@0.1.0/run"), &exe).unwrap();
        std::fs::write(repo.join("demo@0.1.0/plugin.json"), &man).unwrap();
        let cat = repo.join("catalog.json").to_string_lossy().into_owned();
        let good = plugin(vec![
            CatalogFile { path: "plugin.json".into(), url: "demo@0.1.0/plugin.json".into(), sha256: sha256_hex(&man), size: man.len() as u64, executable: false },
            CatalogFile { path: "run".into(), url: "demo@0.1.0/run".into(), sha256: sha256_hex(&exe), size: exe.len() as u64, executable: true },
        ]);
        let mut last = (0, 0);
        assert!(install_one(&good, &cat, &dest, None, &mut |a, b| last = (a, b)).unwrap());
        assert_eq!(last.0, last.1);
        assert_eq!(std::fs::read(dest.join("demo@0.1.0/run")).unwrap(), exe);
        assert!(!install_one(&good, &cat, &dest, None, &mut |_, _| {}).unwrap(), "第二次應該視為已安裝");

        let mut bad = good.clone();
        bad.version = "0.2.0".into();
        bad.files[1].sha256 = "00".repeat(32);
        let e = install_one(&bad, &cat, &dest, None, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("驗證失敗"), "{e}");
        assert!(!dest.join("demo@0.2.0/plugin.json").exists(), "驗證失敗不能留下說明檔");

        let mut evil = good.clone();
        evil.version = "0.3.0".into();
        evil.files[1].path = "../escape".into();
        assert!(install_one(&evil, &cat, &dest, None, &mut |_, _| {}).is_err());

        // 沒有說明檔：以前「安裝成功」但外掛永遠不會出現
        let mut no_manifest = good.clone();
        no_manifest.version = "0.4.0".into();
        no_manifest.files.remove(0);
        let e = install_one(&no_manifest, &cat, &dest, None, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("plugin.json"), "{e}");
        assert!(!dest.join("demo@0.4.0").exists());
    }

    #[test]
    fn rejects_unsafe_ids_versions_and_http() {
        for (id, ver) in [("../evil", "1.0"), ("a/b", "1"), ("ok", "../../x"), ("ok", "1..2"), ("", "1"), ("ok", ""), ("Bad", "1"), ("ok", "1/2")] {
            assert!(check_id_version(id, ver).is_err(), "{id}@{ver} 應該擋下");
        }
        assert!(check_id_version("footwork", "0.1.0").is_ok());
        assert!(check_id_version("perception-rtm", "1.2.3-beta+5").is_ok());
        assert!(check_url("http://example.com/catalog.json").is_err());
        assert!(check_url("https://example.com/catalog.json").is_ok());
        assert!(check_url("http://127.0.0.1:8080/catalog.json").is_ok());
        assert!(check_url("http://[::1]:8080/catalog.json").is_ok(), "IPv6 本機也要接受");
        assert!(check_url("http://[::1].evil.example/catalog.json").is_err());
        let dir = tmp("unsafe");
        let mut p = plugin(vec![]);
        p.id = "../../escape".into();
        assert!(install_one(&p, dir.join("catalog.json").to_str().unwrap(), &dir.join("plugins"), None, &mut |_, _| {}).is_err());
        assert!(!dir.join("escape@0.1.0").exists());
    }

    #[test]
    fn tampered_install_is_not_already_installed() {
        let dir = tmp("tamper2");
        let data = b"#!/bin/sh\necho hi\n".to_vec();
        std::fs::write(dir.join("run"), &data).unwrap();
        let cf = CatalogFile { path: "run".into(), url: "run".into(), sha256: sha256_hex(&data), size: data.len() as u64, executable: true };
        let p = plugin(vec![cf]);
        let inst = dir.join("plugins").join(p.install_dir_name());
        std::fs::create_dir_all(&inst).unwrap();
        std::fs::write(inst.join(MANIFEST_FILE), "{}").unwrap();
        let mut bad = data.clone();
        bad[0] = b'X';
        std::fs::write(inst.join("run"), &bad).unwrap();
        assert!(!already_installed(&inst, &p), "大小相同但內容不同，不能當成裝好");
        std::fs::write(inst.join("run"), &data).unwrap();
        assert!(already_installed(&inst, &p));
    }

    #[test]
    fn locations() {
        assert_eq!(join_location("https://x.org/repo/catalog.json", "a@1/run"), "https://x.org/repo/a@1/run");
        assert_eq!(join_location("/r/catalog.json", "https://y/z"), "https://y/z");
        // 本機路徑照作業系統的規則接：Windows 會得到 /r\a/b（混合分隔符，一樣能開）
        assert_eq!(Path::new(&join_location("/r/catalog.json", "a/b")), Path::new("/r").join("a/b"));
    }
}
