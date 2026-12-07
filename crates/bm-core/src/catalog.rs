//! 外掛庫目錄（catalog.json）：安裝器讀它來列出可裝的功能、下載並驗證檔案。
//!
//! 外掛庫可以是本機資料夾、區網分享或 https 網址；`url` 是相對於 catalog.json 的路徑或完整網址。
//! 安裝位置是 `<資料夾>/plugins/<id>@<版本>/`：新版裝在新資料夾，舊版不覆蓋、不刪除。

use crate::finding::Stage;
use crate::plugin::{PluginKind, PluginStatus};
use serde::{Deserialize, Serialize};

pub const CATALOG_FILE: &str = "catalog.json";
pub const SCHEMA: &str = "bmcoach.catalog/1";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogFile {
    /// 安裝後在外掛資料夾裡的相對路徑
    pub path: String,
    /// 下載位置：相對於 catalog.json，或完整網址
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogPlugin {
    pub id: String,
    pub version: String,
    pub title_zh: String,
    #[serde(default)]
    pub description_zh: String,
    pub kind: PluginKind,
    pub status: PluginStatus,
    pub stage: Stage,
    /// 安裝畫面的分組
    pub group: String,
    /// 核心：一定要裝
    #[serde(default)]
    pub required: bool,
    /// 預設勾選
    #[serde(default)]
    pub recommended: bool,
    /// 要先裝的其他外掛
    #[serde(default)]
    pub depends: Vec<String>,
    #[serde(default)]
    pub files: Vec<CatalogFile>,
}

impl CatalogPlugin {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn install_dir_name(&self) -> String {
        format!("{}@{}", self.id, self.version)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub schema: String,
    pub host_version: String,
    /// 這份目錄給哪個平台（例：linux-x86_64）
    pub platform: String,
    pub plugins: Vec<CatalogPlugin>,
}

impl Catalog {
    pub fn find(&self, id: &str) -> Option<&CatalogPlugin> {
        self.plugins.iter().find(|p| p.id == id)
    }

    /// 依相依關係排好安裝順序（核心優先）；未知或規劃中的 id 略過。
    pub fn install_order(&self, wanted: &[String]) -> Vec<&CatalogPlugin> {
        let mut out: Vec<&CatalogPlugin> = Vec::new();
        fn visit<'a>(c: &'a Catalog, id: &str, out: &mut Vec<&'a CatalogPlugin>, depth: usize) {
            if depth > 16 || out.iter().any(|p| p.id == id) {
                return;
            }
            let Some(p) = c.find(id) else { return };
            if p.status != PluginStatus::Ready {
                return;
            }
            for d in &p.depends {
                visit(c, d, out, depth + 1);
            }
            if !out.iter().any(|q| q.id == id) {
                out.push(p);
            }
        }
        let mut ids: Vec<String> = self.plugins.iter().filter(|p| p.required).map(|p| p.id.clone()).collect();
        ids.extend(wanted.iter().cloned());
        for id in &ids {
            visit(self, id, &mut out, 0);
        }
        out
    }
}

/// 版本比較（語意化版本）：`+` 之後的建置資訊不比；主版號逐段比數字；
/// 同主版號時，有預發行標記（`-beta`、`-rc2`）的比正式版舊；預發行標記逐段比，
/// 數字段比大小、文字段用自然排序（`rc2` < `rc10`）。
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    fn split(s: &str) -> (&str, Option<&str>) {
        let core_pre = s.split('+').next().unwrap_or(s);
        match core_pre.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (core_pre, None),
        }
    }
    fn nums(s: &str) -> Vec<u64> {
        s.split('.').map(|x| x.parse().unwrap_or(0)).collect()
    }
    /// 自然排序：把「文字＋數字」拆開比（rc2 < rc10）
    fn natural(a: &str, b: &str) -> Ordering {
        fn runs(s: &str) -> Vec<(bool, String)> {
            let mut out: Vec<(bool, String)> = Vec::new();
            for ch in s.chars() {
                let d = ch.is_ascii_digit();
                match out.last_mut() {
                    Some((kind, run)) if *kind == d => run.push(ch),
                    _ => out.push((d, ch.to_string())),
                }
            }
            out
        }
        let (ra, rb) = (runs(a), runs(b));
        for (x, y) in ra.iter().zip(&rb) {
            let o = match (x.0, y.0) {
                (true, true) => x.1.parse::<u64>().unwrap_or(u64::MAX).cmp(&y.1.parse::<u64>().unwrap_or(u64::MAX)),
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                (false, false) => x.1.cmp(&y.1),
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        ra.len().cmp(&rb.len())
    }
    let ((ca, pa), (cb, pb)) = (split(a), split(b));
    let (na, nb) = (nums(ca), nums(cb));
    for i in 0..na.len().max(nb.len()) {
        let (x, y) = (na.get(i).copied().unwrap_or(0), nb.get(i).copied().unwrap_or(0));
        if x != y {
            return x.cmp(&y);
        }
    }
    match (pa, pb) {
        (None, None) => Ordering::Equal,
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (Some(x), Some(y)) => {
            let (ix, iy): (Vec<&str>, Vec<&str>) = (x.split('.').collect(), y.split('.').collect());
            for (p, q) in ix.iter().zip(&iy) {
                let o = natural(p, q);
                if o != Ordering::Equal {
                    return o;
                }
            }
            ix.len().cmp(&iy.len())
        }
    }
}

/// 外掛編號與版本只能用安全的字元：會變成資料夾名稱 `<編號>@<版本>`，不能藏 `/`、`..`。
pub fn check_id_version(id: &str, version: &str) -> Result<(), String> {
    let id_ok = !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let ver_ok = !version.is_empty()
        && version.len() <= 32
        && version.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '+')
        && version.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && !version.contains("..");
    if id_ok && ver_ok {
        Ok(())
    } else {
        Err(format!("外掛目錄裡有不安全的編號或版本：「{id}」@「{version}」"))
    }
}

/// 這個執行檔的平台名稱。
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以前：1.0.0-beta ＝ 1.0.0、rc2 ＝ rc10、1.0.0+5 > 1.0.0 → 預發行升正式版不會被當成更新。
    #[test]
    fn versions_follow_semver() {
        use std::cmp::Ordering::*;
        assert_eq!(version_cmp("1.0.0-beta", "1.0.0"), Less);
        assert_eq!(version_cmp("0.1.0-rc2", "0.1.0-rc10"), Less);
        assert_eq!(version_cmp("1.0.0+5", "1.0.0"), Equal);
        assert_eq!(version_cmp("1.0.0-alpha", "1.0.0-alpha.1"), Less);
        assert_eq!(version_cmp("1.0.0-alpha.1", "1.0.0-beta"), Less);
        assert_eq!(version_cmp("1.2.0", "1.10.0"), Less);
        assert_eq!(version_cmp("0.2.0", "0.1.9"), Greater);
    }

    fn plug(id: &str, req: bool, deps: &[&str], status: PluginStatus) -> CatalogPlugin {
        CatalogPlugin {
            id: id.into(),
            version: "0.1.0".into(),
            title_zh: id.into(),
            description_zh: String::new(),
            kind: PluginKind::Analysis,
            status,
            stage: Stage::Initial,
            group: "x".into(),
            required: req,
            recommended: false,
            depends: deps.iter().map(|s| s.to_string()).collect(),
            files: vec![],
        }
    }

    #[test]
    fn order_puts_required_and_deps_first() {
        let c = Catalog {
            schema: SCHEMA.into(),
            host_version: "0.1.0".into(),
            platform: platform(),
            plugins: vec![
                plug("contrast", false, &["footwork"], PluginStatus::Ready),
                plug("footwork", false, &["hits"], PluginStatus::Ready),
                plug("import", true, &[], PluginStatus::Ready),
                plug("hits", true, &["import"], PluginStatus::Ready),
                plug("future", false, &[], PluginStatus::Planned),
            ],
        };
        let ids: Vec<&str> = c.install_order(&["contrast".into(), "future".into()]).iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["import", "hits", "footwork", "contrast"]);
    }

    #[test]
    fn versions() {
        use std::cmp::Ordering::*;
        assert_eq!(version_cmp("0.10.0", "0.9.9"), Greater);
        assert_eq!(version_cmp("1.0", "1.0.0"), Equal);
        assert_eq!(version_cmp("0.1.0", "0.2.0"), Less);
    }
}
