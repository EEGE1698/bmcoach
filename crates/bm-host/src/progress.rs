//! 長期追蹤：跨專案的關鍵數字變化，加上這週該練什麼。

use crate::home::Home;
use crate::templates;
use bm_core::finding::{Finding, FindingLog};
use bm_core::plugin::read_json;
use bm_core::project::{ProjectFile, FINDINGS_FILE, PROJECT_FILE, RUNS_FILE};
use bm_core::report::RunSummary;
use serde_json::{json, Value};

/// 長期追蹤：每個專案最近一次的關鍵數字，依時間排成一條條線；加上這週該練什麼。
pub fn progress(home: &Home) -> Value {
    let dirs: Vec<std::path::PathBuf> = std::fs::read_dir(home.projects()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    progress_of(&dirs)
}

/// 指定的專案資料夾（CLI 可以列在家目錄以外的專案）。
pub fn progress_of(dirs: &[std::path::PathBuf]) -> Value {
    // (時間, 資料夾, 編號＝資料夾名稱, 顯示名稱, 數字)
    let mut rows: Vec<(u64, std::path::PathBuf, String, String, std::collections::BTreeMap<String, f64>)> = Vec::new();
    for d in dirs {
        let Ok(pf) = read_json::<ProjectFile>(&d.join(PROJECT_FILE)) else { continue };
        let Ok(m) = read_json::<std::collections::BTreeMap<String, f64>>(&d.join(crate::run::RUN_METRICS_FILE)) else { continue };
        let runs: Vec<RunSummary> = read_json(&d.join(RUNS_FILE)).unwrap_or_default();
        let when = runs.last().map(|r| r.started_unix).filter(|&u| u > 0).unwrap_or(pf.created_unix);
        let id = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        rows.push((when, d.clone(), id.clone(), pf.name.unwrap_or(id), m));
    }
    rows.sort_by_key(|r| r.0);
    let base = templates::baseline();
    let mut series: std::collections::BTreeMap<String, Vec<Value>> = std::collections::BTreeMap::new();
    for (when, _, id, name, m) in &rows {
        for (k, v) in m {
            if bm_core::metrics::metric_label(k).is_some() && v.is_finite() {
                series.entry(k.clone()).or_default().push(json!({ "unix": when, "project": id, "name": name, "value": v }));
            }
        }
    }
    let series: Vec<Value> = series
        .into_iter()
        .map(|(k, pts)| {
            let (label, scale, unit, digits) = bm_core::metrics::metric_label(&k).unwrap_or(("", 1.0, "", 2));
            let b = base.metrics.get(&k);
            // 跟上一次比：依「越低／越高越好」說進步或退步
            let trend = if pts.len() >= 2 {
                let (a, z) = (pts[pts.len() - 2]["value"].as_f64().unwrap_or(0.0), pts[pts.len() - 1]["value"].as_f64().unwrap_or(0.0));
                match (b, b.and_then(|b| b.better.as_deref())) {
                    (_, Some("lower")) if z < a => "better",
                    (_, Some("lower")) if z > a => "worse",
                    (_, Some("higher")) if z > a => "better",
                    (_, Some("higher")) if z < a => "worse",
                    // 只有範圍、沒有方向的：看離基準範圍近了還是遠了
                    (Some(b), None) => {
                        let off = |v: f64| if v < b.lo { b.lo - v } else if v > b.hi { v - b.hi } else { 0.0 };
                        let (da, dz) = (off(a), off(z));
                        if da == 0.0 && dz == 0.0 {
                            "inside"
                        } else if dz < da {
                            "better"
                        } else if dz > da {
                            "worse"
                        } else {
                            "flat"
                        }
                    }
                    _ => "flat",
                }
            } else {
                "single"
            };
            json!({ "key": k, "label_zh": label, "scale": scale, "unit": unit, "digits": digits, "points": pts,
                    "band": b.map(|b| json!({ "lo": b.lo, "hi": b.hi, "better": b.better })), "trend": trend })
        })
        .collect();
    // 這週練什麼：最近一次有結論的專案，前三項發現的練習與達標
    let mut practice = Vec::new();
    for (_, dir, id, name, _) in rows.iter().rev() {
        let log = FindingLog::load(&dir.join(FINDINGS_FILE));
        let top: Vec<&Finding> = log.ranked().into_iter().take(3).collect();
        if top.is_empty() {
            continue;
        }
        for f in top {
            // 只列證據等級允許給的練習（被暫扣的不列）
            let (allowed, _) = f.advice_split();
            if let Some(a) = f.practice.as_ref().filter(|p| allowed.iter().any(|x| *x == *p)) {
                // 這項練習要看哪個數字（有的話，介面把它的變化畫在練習旁邊）
                let metric = bm_core::metrics::metric_for_finding(&f.id).filter(|k| series.iter().any(|s| s["key"] == *k));
                practice.push(json!({ "project": id, "project_name": name, "title_zh": f.title_zh, "practice_zh": a.text_zh, "target_zh": f.target_zh, "metric": metric }));
            }
        }
        break;
    }
    // 排序：跟這週練習有關的數字照練習的順序排前面，其他照原本的順序
    let linked: Vec<String> = practice.iter().filter_map(|p| p["metric"].as_str().map(String::from)).collect();
    let mut series = series;
    series.sort_by_key(|s| linked.iter().position(|k| s["key"] == *k).unwrap_or(usize::MAX));
    json!({ "series": series, "practice": practice, "n_projects": rows.len() })
}

