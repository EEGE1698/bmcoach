//! 稽核：整個程式碼庫（Rust、Python 外掛、腳本）不得出現刪除或改名檔案的呼叫（照 docs/ARCHITECTURE.md 的「不刪檔」原則）。
//!
//! 系統只讀使用者的影片與資料；自己產生的檔案也只新增、覆寫自己的索引，不刪、不搬。
//! 若將來真的需要，必須把那一行加進 ALLOWLIST 並寫明理由；清單過期也會失敗。

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &["remove_file", "remove_dir", "remove_dir_all", "fs::rename", "std::fs::rename", ".rename("];
/// Python 外掛（影片轉骨架）與介面腳本、測試腳本也一樣：不刪、不改名、不覆蓋式搬移。
const FORBIDDEN_PY: &[&str] = &["os.remove(", "os.unlink(", "os.rmdir(", "os.removedirs(", "shutil.rmtree(", "shutil.move(", "os.rename(", "os.replace(", ".unlink(", ".rmdir("];

/// (檔案相對路徑, 片段, 理由)。目前為空：系統裡沒有任何刪除或改名。
const ALLOWLIST: &[(&str, &str, &str)] = &[];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') {
                rust_files(&p, out);
            }
        } else if name.ends_with(".rs") || name.ends_with(".py") || name.ends_with(".js") || name.ends_with(".sh") {
            out.push(p);
        }
    }
}

#[test]
fn no_file_deletion_or_rename_anywhere() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    rust_files(&root.join("plugins"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    rust_files(&root.join("scripts"), &mut files);
    rust_files(&root.join("tools"), &mut files);
    // Colab 程式也照同一條規矩：只複製、不刪不搬
    rust_files(&root.join("colab"), &mut files);
    assert!(files.len() > 10, "找不到原始碼，路徑可能錯了：{}", root.display());
    let mut hits = Vec::new();
    let mut used_allow = vec![false; ALLOWLIST.len()];
    for f in &files {
        if f.ends_with("no_delete_audit.rs") {
            continue;
        }
        let text = fs::read_to_string(f).unwrap_or_default();
        let rel = f.strip_prefix(&root).unwrap_or(f).to_string_lossy().replace('\\', "/");
        let pats: &[&str] = if rel.ends_with(".rs") { FORBIDDEN } else if rel.ends_with(".py") { FORBIDDEN_PY } else { &["rm -", "rm  -", "rmdir ", "unlink "] };
        for (ln, line) in text.lines().enumerate() {
            for pat in pats {
                if line.contains(pat) {
                    match ALLOWLIST.iter().position(|(file, frag, _)| rel.ends_with(file) && line.contains(frag)) {
                        Some(i) => used_allow[i] = true,
                        None => hits.push(format!("{}:{}: {}", rel, ln + 1, line.trim())),
                    }
                }
            }
        }
    }
    assert!(hits.is_empty(), "發現刪除或改名檔案的呼叫：\n{}", hits.join("\n"));
    let stale: Vec<_> = ALLOWLIST.iter().zip(&used_allow).filter(|(_, u)| !**u).map(|(a, _)| a.0).collect();
    assert!(stale.is_empty(), "ALLOWLIST 有過期項目：{stale:?}");
}
