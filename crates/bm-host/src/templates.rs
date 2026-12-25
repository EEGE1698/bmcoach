//! 範本：內建基準＋你存的（從專案建立，例如教練、想學的選手的影片分析結果）。
//!
//! 存在 `<home>/templates/<編號>.json`：只新增，不覆寫、不刪。專案選了範本時，複製一份到專案資料夾的
//! `template.json`（範本比對外掛讀這份），之後原範本怎麼變都不影響已經分析過的結果。

use crate::home::Home;
use crate::projectops::{self, TEMPLATE_FILE};
use bm_core::files::{MetricBand, TemplateFile, TEMPLATE_SCHEMA};
use bm_core::metrics::{fmt_metric, metric_label, tolerance};
use bm_core::plugin::{read_json, write_json_safe};
use bm_core::court::Handedness;
use bm_core::time::unix_now;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const BASELINE: &str = include_str!("../../../plugins/templates/baseline.json");
pub const RUN_METRICS_FILE: &str = crate::run::RUN_METRICS_FILE;

pub fn baseline() -> TemplateFile {
    serde_json::from_str(BASELINE).expect("內建基準格式錯誤")
}

pub fn dir(home: &Home) -> PathBuf {
    home.root.join("templates")
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub id: String,
    pub name_zh: String,
    pub kind: String,
    pub description_zh: String,
    pub n_metrics: usize,
    pub sources: Vec<String>,
    pub traits_zh: Vec<String>,
    pub created_unix: u64,
}

impl From<&TemplateFile> for Summary {
    fn from(t: &TemplateFile) -> Self {
        Summary {
            id: t.id.clone(),
            name_zh: t.name_zh.clone(),
            kind: t.kind.clone(),
            description_zh: t.description_zh.clone(),
            n_metrics: t.metrics.len(),
            sources: t.sources.clone(),
            traits_zh: t.traits_zh.clone(),
            created_unix: t.created_unix,
        }
    }
}

/// 內建基準與五個項目的職業基準在最前面，其他依建立時間新到舊。讀不懂的檔案略過。
pub fn list(home: &Home) -> Vec<TemplateFile> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir(home)) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            if let Ok(t) = read_json::<TemplateFile>(&p) {
                if t.schema == TEMPLATE_SCHEMA && t.kind != "baseline" {
                    out.push(t);
                }
            }
        }
    }
    out.sort_by_key(|t| std::cmp::Reverse(t.created_unix));
    let mut all = vec![baseline()];
    all.extend(bm_core::project::Discipline::ALL.into_iter().map(crate::tactics::baseline));
    all.extend(out);
    all
}

pub fn get(home: &Home, id: &str) -> Option<TemplateFile> {
    list(home).into_iter().find(|t| t.id == id)
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "player".into() } else { out.chars().take(24).collect() }
}

/// 從一個或多個專案最近一次的關鍵數字建範本。
/// 一個專案：平均＝那次的值，範圍＝容許範圍；多個：平均與標準差（範圍至少是容許範圍）。
/// 「越低／越高越好」沿用內建基準的設定；跟基準差很多的指標列成這個人的特點。
pub fn build(name: &str, projects: &[(String, PathBuf)], kind: &str) -> Result<TemplateFile, String> {
    if name.trim().is_empty() {
        return Err("範本要有名稱".into());
    }
    let mut values: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut hands = Vec::new();
    let mut names = Vec::new();
    for (pname, pdir) in projects {
        let m: BTreeMap<String, f64> = read_json(&pdir.join(RUN_METRICS_FILE)).map_err(|_| format!("「{pname}」還沒有分析結果（先跑一次分析）"))?;
        // 只收給人看的指標（內部用的品質數字，例如重投影誤差，不放進範本）
        for (k, v) in m {
            if v.is_finite() && metric_label(&k).is_some() {
                values.entry(k).or_default().push(v);
            }
        }
        if let Ok(pf) = projectops::load(pdir) {
            hands.push(pf.handedness);
        }
        names.push(pname.clone());
    }
    if values.is_empty() {
        return Err("這些專案沒有可以當範本的數字（需要步法、球種、發力鏈等分析的結果）".into());
    }
    let base = baseline();
    let mut metrics = BTreeMap::new();
    let mut traits = Vec::new();
    for (k, vs) in values {
        let n = vs.len() as f64;
        let mean = vs.iter().sum::<f64>() / n;
        let sd = if vs.len() >= 2 { (vs.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt() } else { 0.0 };
        let half = tolerance(&k, mean).max(sd);
        let better = base.metrics.get(&k).and_then(|b| b.better.clone());
        if let (Some(b), Some((label, _, _, _))) = (base.metrics.get(&k), metric_label(&k)) {
            if mean < b.lo || mean > b.hi {
                traits.push(format!("{label} {}（基準 {}–{}）", fmt_metric(&k, mean), fmt_metric(&k, b.lo), fmt_metric(&k, b.hi)));
            }
        }
        metrics.insert(
            k,
            MetricBand { mean, lo: mean - half, hi: mean + half, n: vs.len() as u32, source_zh: Some(format!("從 {} 個專案建立", vs.len())), better },
        );
    }
    let handedness = match hands.first() {
        Some(h) if hands.iter().all(|x| x == h) => Some(*h),
        _ => None,
    };
    let now = unix_now();
    Ok(TemplateFile {
        schema: TEMPLATE_SCHEMA.into(),
        id: format!("{}-{now}", slug(name)),
        name_zh: name.trim().to_string(),
        kind: kind.into(),
        description_zh: format!("從「{}」的分析結果建立", names.join("」「")),
        handedness,
        metrics,
        traits_zh: traits,
        sources: names,
        created_unix: now,
    })
}

/// 存成新檔（同名就換編號，不覆寫）。回傳編號。
pub fn save(home: &Home, t: &TemplateFile) -> Result<String, String> {
    let d = dir(home);
    std::fs::create_dir_all(&d).map_err(|e| format!("無法建立 {}：{e}", d.display()))?;
    for i in 0..100 {
        let id = if i == 0 { t.id.clone() } else { format!("{}-{}", t.id, i + 1) };
        let p = d.join(format!("{id}.json"));
        if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            let mut t2 = t.clone();
            t2.id = id.clone();
            let text = serde_json::to_string_pretty(&t2).map_err(|e| e.to_string())?;
            std::io::Write::write_all(&mut f, text.as_bytes()).map_err(|e| e.to_string())?;
            return Ok(id);
        }
    }
    Err("範本編號重複太多次".into())
}

/// 專案改用某個範本（None＝回到內建基準）。下次分析生效。
pub fn apply(project_dir: &Path, t: Option<&TemplateFile>) -> Result<(), String> {
    crate::projectops::ensure_not_running(project_dir)?;
    let mut pf = projectops::load(project_dir)?;
    match t {
        Some(t) if t.id != "baseline" => {
            write_json_safe(&project_dir.join(TEMPLATE_FILE), t)?;
            pf.template = Some(t.id.clone());
        }
        _ => pf.template = None,
    }
    write_json_safe(&project_dir.join(bm_core::project::PROJECT_FILE), &pf)
}

#[derive(Debug, Clone, Serialize)]
pub struct Shadow {
    pub id: String,
    pub name_zh: String,
    /// 平均差距（以範本範圍寬度為單位）：越小越像
    pub distance: f64,
    pub shared: usize,
    pub verdict_zh: String,
}

/// 找影子：你的數字跟每個存下來的選手範本比，最像的在前面（至少要有 3 個共同指標）。
pub fn shadows(home: &Home, metrics: &BTreeMap<String, f64>) -> Vec<Shadow> {
    let mut out = Vec::new();
    for t in list(home) {
        if t.kind == "baseline" {
            continue;
        }
        let mut zs = Vec::new();
        for (k, b) in &t.metrics {
            let Some(&v) = metrics.get(k) else { continue };
            if !v.is_finite() {
                continue;
            }
            let width = (b.hi - b.lo).max(2.0 * tolerance(k, b.mean) * 0.5).max(1e-6);
            zs.push((v - b.mean).abs() / width);
        }
        if zs.len() < 3 {
            continue;
        }
        let d = zs.iter().sum::<f64>() / zs.len() as f64;
        let verdict = if d < 0.5 { "很像" } else if d < 1.0 { "有點像" } else { "不太像" };
        out.push(Shadow { id: t.id.clone(), name_zh: t.name_zh.clone(), distance: d, shared: zs.len(), verdict_zh: verdict.into() });
    }
    out.sort_by(|a, b| a.distance.partial_cmp(&b.distance).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// 範本的持拍手跟專案不同時提醒（左右手的球路、站位是鏡像的）。
pub fn hand_note(t: &TemplateFile, hand: Handedness) -> Option<String> {
    match t.handedness {
        Some(h) if h != hand => Some("這個範本跟你的持拍手不同，球路與站位相關的指標要反過來看".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(root: &Path, name: &str, m: &[(&str, f64)]) -> (String, PathBuf) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        let map: BTreeMap<String, f64> = m.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        bm_core::plugin::write_json(&d.join(RUN_METRICS_FILE), &map).unwrap();
        (name.to_string(), d)
    }

    #[test]
    fn build_save_and_find_shadow() {
        let root = std::env::temp_dir().join(format!("bm-tpl-{}-{}", std::process::id(), unix_now()));
        let home = Home { root: root.join("home") };
        // 攻擊型：進攻比例 85%、90%（基準 35–70%）→ 要列成特點；內部品質數字不放進範本
        let a = project(&root, "coach-1", &[("footwork.split_rate", 1.0), ("footwork.first_step_s", 0.2), ("strokes.share.smash", 0.40), ("strokes.attack_ratio", 0.85), ("pose3d.mean_reproj_px", 0.3)]);
        let b = project(&root, "coach-2", &[("footwork.split_rate", 0.9), ("footwork.first_step_s", 0.22), ("strokes.share.smash", 0.36), ("strokes.attack_ratio", 0.9)]);
        let t = build("林教練", &[a, b], "player").unwrap();
        assert_eq!(t.metrics["footwork.split_rate"].n, 2);
        assert!((t.metrics["footwork.split_rate"].mean - 0.95).abs() < 1e-9);
        assert_eq!(t.metrics["footwork.first_step_s"].better.as_deref(), Some("lower"), "方向沿用基準");
        assert!(t.traits_zh.iter().any(|x| x.contains("進攻比例")), "進攻比例超出基準很多，要列成特點：{:?}", t.traits_zh);
        assert!(!t.metrics.contains_key("pose3d.mean_reproj_px"), "內部品質數字不放進範本");
        let id1 = save(&home, &t).unwrap();
        let id2 = save(&home, &t).unwrap();
        assert_ne!(id1, id2, "同名不能覆寫");
        assert_eq!(list(&home)[0].id, "baseline");
        let me: BTreeMap<String, f64> =
            [("footwork.split_rate", 0.93), ("footwork.first_step_s", 0.21), ("strokes.share.smash", 0.38), ("strokes.attack_ratio", 0.87)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let sh = shadows(&home, &me);
        assert_eq!(sh.len(), 2);
        assert_eq!(sh[0].verdict_zh, "很像");
        let far: BTreeMap<String, f64> =
            [("footwork.split_rate", 0.2), ("footwork.first_step_s", 0.5), ("strokes.share.smash", 0.02), ("strokes.attack_ratio", 0.1)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        assert_eq!(shadows(&home, &far)[0].verdict_zh, "不太像");
    }

    #[test]
    fn project_without_results_is_rejected() {
        let root = std::env::temp_dir().join(format!("bm-tpl2-{}-{}", std::process::id(), unix_now()));
        std::fs::create_dir_all(root.join("empty")).unwrap();
        assert!(build("x", &[("empty".into(), root.join("empty"))], "player").is_err());
    }
}
