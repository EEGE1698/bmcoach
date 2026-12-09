//! 打包工具：把 release 建置結果整理成「極小主程式＋外掛庫」。
//!
//! ```text
//! cargo build --profile dist --workspace
//! cargo run --release -p bm-pack -- [--target-dir target/dist] [--out dist]
//! ```
//!
//! 產出 `dist/bmcoach-<版本>-<平台>/`：
//! - `bmcoach`（主程式）
//! - `repo/catalog.json`＋`repo/<id>@<版本>/…`（外掛庫，安裝器從這裡下載並驗證）
//!
//! 只建立新檔，不覆蓋、不刪除：輸出資料夾已存在就換一個新名字。

use bm_core::catalog::{platform, Catalog, CatalogFile, CatalogPlugin, CATALOG_FILE, SCHEMA};
use bm_core::plugin::{read_json, Manifest, PluginStatus, MANIFEST_FILE};
use bm_core::sha256::sha256_hex;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn main() {
    if let Err(e) = run() {
        eprintln!("錯誤：{e}");
        std::process::exit(1);
    }
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn exe_name(base: &str) -> String {
    if cfg!(windows) {
        format!("{base}.exe")
    } else {
        base.to_string()
    }
}

/// 複製檔案（新檔），回傳 (sha256, 大小)。
fn copy_new(src: &Path, dst: &Path, executable: bool) -> Result<(String, u64), String> {
    if dst.exists() {
        return Err(format!("{} 已存在（不覆蓋）", dst.display()));
    }
    let data = std::fs::read(src).map_err(|e| format!("讀不到 {}：{e}", src.display()))?;
    // install.files 可以有子資料夾（例：lib/x.py）
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("無法建立 {}：{e}", parent.display()))?;
    }
    std::fs::write(dst, &data).map_err(|e| format!("無法寫入 {}：{e}", dst.display()))?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dst, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    let _ = executable;
    Ok((sha256_hex(&data), data.len() as u64))
}

fn fresh_dir(base: &Path) -> Result<PathBuf, String> {
    for i in 0..1000 {
        let p = if i == 0 { base.to_path_buf() } else { PathBuf::from(format!("{}-{}", base.display(), i + 1)) };
        if !p.exists() {
            std::fs::create_dir_all(&p).map_err(|e| format!("無法建立 {}：{e}", p.display()))?;
            return Ok(p);
        }
    }
    Err("找不到可用的輸出資料夾名稱".into())
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = std::env::current_dir().map_err(|e| e.to_string())?;
    let target = PathBuf::from(arg(&args, "--target-dir").unwrap_or_else(|| "target/dist".into()));
    let out_base = PathBuf::from(arg(&args, "--out").unwrap_or_else(|| "dist".into()));
    let plugins_dir = PathBuf::from(arg(&args, "--plugins").unwrap_or_else(|| "plugins".into()));
    let version = bm_core::VERSION;
    let plat = platform();

    let host_src = target.join(exe_name("bmcoach"));
    if !host_src.is_file() {
        return Err(format!("找不到主程式 {}；先執行 cargo build --profile dist --workspace", host_src.display()));
    }
    let out = fresh_dir(&out_base.join(format!("bmcoach-{version}-{plat}")))?;
    let repo = out.join("repo");
    std::fs::create_dir_all(&repo).map_err(|e| e.to_string())?;

    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root.join(&plugins_dir))
        .map_err(|e| format!("讀不到 {}：{e}", plugins_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(MANIFEST_FILE).is_file())
        .collect();
    dirs.sort();

    let mut plugins = Vec::new();
    for d in dirs {
        let mpath = d.join(MANIFEST_FILE);
        let m: Manifest = read_json(&mpath)?;
        let raw: Value = read_json(&mpath)?;
        let inst = raw.get("install").cloned().unwrap_or(Value::Null);
        let group = inst.get("group").and_then(Value::as_str).unwrap_or("other").to_string();
        let required = inst.get("required").and_then(Value::as_bool).unwrap_or(false);
        let recommended = inst.get("recommended").and_then(Value::as_bool).unwrap_or(false);
        let depends: Vec<String> =
            inst.get("depends").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        // 跟安裝器同一套規則：不安全的編號或版本會讓產生的外掛目錄整份被拒（也可能寫到 repo 外面）
        bm_core::catalog::check_id_version(&m.id, &m.version).map_err(|e| format!("{}：{e}", mpath.display()))?;
        let mut cp = CatalogPlugin {
            id: m.id.clone(),
            version: m.version.clone(),
            title_zh: m.title_zh.clone(),
            description_zh: m.description_zh.clone(),
            kind: m.kind,
            status: m.status,
            stage: m.stage,
            group,
            required,
            recommended,
            depends,
            files: Vec::new(),
        };
        if m.status == PluginStatus::Ready && m.runtime.as_deref() == Some("python") {
            // Python 外掛：照 install.files 從原始碼資料夾複製（預設只有 entry）；套件與模型由外掛第一次執行時下載
            let entry = m.entry.clone().ok_or(format!("{} 沒有 entry", m.id))?;
            let mut files: Vec<String> =
                inst.get("files").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            if !files.contains(&entry) {
                files.push(entry.clone());
            }
            let sub = cp.install_dir_name();
            let pdir = repo.join(&sub);
            std::fs::create_dir_all(&pdir).map_err(|e| e.to_string())?;
            for f in &files {
                if f.contains("..") || Path::new(f).is_absolute() {
                    return Err(format!("{} 的檔案路徑不安全：{f}", m.id));
                }
                let src = d.join(f);
                if !src.is_file() {
                    return Err(format!("找不到外掛檔案 {}", src.display()));
                }
                let (h, sz) = copy_new(&src, &pdir.join(f), false)?;
                cp.files.push(CatalogFile { path: f.clone(), url: format!("{sub}/{f}"), sha256: h, size: sz, executable: false });
            }
            let (h1, s1) = copy_new(&mpath, &pdir.join(MANIFEST_FILE), false)?;
            cp.files.push(CatalogFile { path: MANIFEST_FILE.into(), url: format!("{sub}/{MANIFEST_FILE}"), sha256: h1, size: s1, executable: false });
        } else if m.status == PluginStatus::Ready {
            let entry = m.entry.clone().ok_or(format!("{} 沒有 entry", m.id))?;
            let exe = exe_name(&entry);
            let src = target.join(&exe);
            if !src.is_file() {
                return Err(format!("找不到外掛執行檔 {}", src.display()));
            }
            let sub = cp.install_dir_name();
            let pdir = repo.join(&sub);
            std::fs::create_dir_all(&pdir).map_err(|e| e.to_string())?;
            let (h1, s1) = copy_new(&mpath, &pdir.join(MANIFEST_FILE), false)?;
            let (h2, s2) = copy_new(&src, &pdir.join(&exe), true)?;
            cp.files.push(CatalogFile { path: MANIFEST_FILE.into(), url: format!("{sub}/{MANIFEST_FILE}"), sha256: h1, size: s1, executable: false });
            cp.files.push(CatalogFile { path: exe.clone(), url: format!("{sub}/{exe}"), sha256: h2, size: s2, executable: true });
        } else {
            // 規劃中：只放說明檔（安裝後會出現在報告的「規劃中」清單）
            let sub = cp.install_dir_name();
            let pdir = repo.join(&sub);
            std::fs::create_dir_all(&pdir).map_err(|e| e.to_string())?;
            let (h1, s1) = copy_new(&mpath, &pdir.join(MANIFEST_FILE), false)?;
            cp.files.push(CatalogFile { path: MANIFEST_FILE.into(), url: format!("{sub}/{MANIFEST_FILE}"), sha256: h1, size: s1, executable: false });
        }
        plugins.push(cp);
    }
    let catalog = Catalog { schema: SCHEMA.into(), host_version: version.into(), platform: plat.clone(), plugins };
    let cat_path = repo.join(CATALOG_FILE);
    let s = serde_json::to_string_pretty(&catalog).map_err(|e| e.to_string())?;
    std::fs::write(&cat_path, s + "\n").map_err(|e| e.to_string())?;
    let (_, host_size) = copy_new(&host_src, &out.join(exe_name("bmcoach")), true)?;
    // 發行清單：這一包裡每個檔案的 SHA-256、外掛、測試結果、規格狀態。報告或文件要引用「這一版」時以它為準
    write_release(&out, version, &plat, &catalog, arg(&args, "--tests"))?;

    println!("打包完成：{}", out.display());
    println!("  主程式 bmcoach            {:>8.1} KB", host_size as f64 / 1024.0);
    let mut total = 0;
    for p in catalog.plugins.iter().filter(|p| p.status == PluginStatus::Ready) {
        total += p.size();
        println!("  外掛 {:<20} {:>8.1} KB  {}{}", p.id, p.size() as f64 / 1024.0, p.title_zh, if p.required { "（核心）" } else { "" });
    }
    println!("  外掛合計                  {:>8.1} KB", total as f64 / 1024.0);
    println!("  規劃中 {} 個（只有說明檔，安裝後列在報告的「規劃中」清單）", catalog.plugins.iter().filter(|p| p.status == PluginStatus::Planned).count());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bm-pack-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Python 外掛的 install.files 有子資料夾（lib/x.py）：以前複製前沒建父資料夾，打包失敗。
    #[test]
    fn copies_into_subfolders() {
        let d = tmp("sub");
        std::fs::write(d.join("x.py"), "print(1)").unwrap();
        let (_, n) = copy_new(&d.join("x.py"), &d.join("out").join("lib").join("x.py"), false).unwrap();
        assert_eq!(n, 8);
        assert!(copy_new(&d.join("x.py"), &d.join("out").join("lib").join("x.py"), false).is_err(), "不覆蓋");
    }
}

/// `RELEASE.json`（給程式比對）＋`RELEASE.md`（給人看）。
fn write_release(out: &Path, version: &str, plat: &str, catalog: &Catalog, tests: Option<String>) -> Result<(), String> {
    fn walk(dir: &Path, base: &Path, acc: &mut Vec<(String, u64, String)>) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                walk(&p, base, acc)?;
            } else {
                let rel = p.strip_prefix(base).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
                if rel.starts_with("RELEASE.") {
                    continue;
                }
                let data = std::fs::read(&p).map_err(|e| format!("讀不到 {}：{e}", p.display()))?;
                acc.push((rel, data.len() as u64, sha256_hex(&data)));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(out, out, &mut files)?;
    let ready: Vec<&CatalogPlugin> = catalog.plugins.iter().filter(|p| p.status != PluginStatus::Planned).collect();
    let planned: Vec<&CatalogPlugin> = catalog.plugins.iter().filter(|p| p.status == PluginStatus::Planned).collect();
    let spec = [
        "0.1.0 基礎版，含 2026-12 的修正（狀態檔防斷電、專案鎖、外掛寫入限制與逾時、三角化幾何檢查、骨架檔省記憶體）與介面改動（人形外殼、低飽和配色、疊影對比、殘影、節拍帶、存成短片、骨架開關）",
        "2026-12-07c 修正：第二個主程式不會砍掉正在跑的分析、分析中不能改設定、外掛寫入宣告限縮、站著沒動不算看不到、另外給的聲音檔優先、這次沒選的發現另外列",
        "2026-12-07d 修正：CI 三平台（端到端測試不再默默略過、macOS 行程檢查、Windows 路徑測試）；介面依 AI 介面 8 個通病調整：圓角分級、首頁靠左與照比例的球場、進步頁以這週練習與它的數字為主、對照動畫只配步法類發現",
        "2026-12-08 新增：影片轉骨架可以在自己的 Colab 跑（選用，colab/；用的是同一支 perception.py）；骨架表頭帶影片身分，和原片一起匯入時自動配對、照影片順序排機位；匯入時找回各機位的聲音",
        "尚未完成：Windows 的孤兒外掛清理（Job Object）、外掛目錄簽章、真實影片的準確度驗證（需要模型權重）、在真的 Colab 上跑過、最終結果匯出成單一檔案",
        "V3 運動科學整合的身體模型層、統整器、一球一頁、一場一頁、讀拍訓練：設計中，這一包沒有",
    ];
    let json = serde_json::json!({
        "product": "bmcoach",
        "version": version,
        "platform": plat,
        "built_unix": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        "plugins_ready": ready.iter().map(|p| format!("{}@{}", p.id, p.version)).collect::<Vec<_>>(),
        "plugins_planned": planned.iter().map(|p| format!("{}@{}", p.id, p.version)).collect::<Vec<_>>(),
        "tests": tests,
        "spec_status_zh": spec,
        "files": files.iter().map(|(p, s, h)| serde_json::json!({ "path": p, "size": s, "sha256": h })).collect::<Vec<_>>(),
    });
    std::fs::write(out.join("RELEASE.json"), serde_json::to_string_pretty(&json).map_err(|e| e.to_string())? + "\n").map_err(|e| e.to_string())?;
    let mut md = format!("# bmcoach {version}（{plat}）\n\n");
    md += &format!("可用外掛 {} 個、規劃中 {} 個。\n\n", ready.len(), planned.len());
    md += "## 這一包有什麼\n\n";
    for s in spec {
        md += &format!("- {s}\n");
    }
    if let Some(t) = &json["tests"].as_str() {
        md += &format!("\n## 測試\n\n{t}\n");
    }
    md += "\n## 檔案（SHA-256）\n\n| 檔案 | 大小 | SHA-256 |\n|---|---:|---|\n";
    for (p, s, h) in &files {
        md += &format!("| `{p}` | {s} | `{h}` |\n");
    }
    std::fs::write(out.join("RELEASE.md"), md).map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod release_tests {
    use super::*;

    #[test]
    fn release_manifest_lists_every_file_and_what_is_not_included() {
        let d = std::env::temp_dir().join(format!("bm-release-{}", std::process::id()));
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::fs::write(d.join("bmcoach"), b"host").unwrap();
        std::fs::write(d.join("repo").join("catalog.json"), b"{}").unwrap();
        let cat = Catalog { schema: SCHEMA.into(), host_version: "0.1.0".into(), platform: "linux-x86_64".into(), plugins: vec![] };
        write_release(&d, "0.1.0", "linux-x86_64", &cat, Some("Rust 1/1".into())).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(d.join("RELEASE.json")).unwrap()).unwrap();
        let files: Vec<&str> = v["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
        assert_eq!(files, ["bmcoach", "repo/catalog.json"]);
        assert_eq!(v["files"][0]["sha256"], sha256_hex(b"host"));
        assert!(v["spec_status_zh"].to_string().contains("這一包沒有"), "要寫明沒包含的部分");
        assert!(std::fs::read_to_string(d.join("RELEASE.md")).unwrap().contains("Rust 1/1"));
    }
}
