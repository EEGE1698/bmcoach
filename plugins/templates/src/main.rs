//! 外掛：範本比對（找影子）。
//!
//! 沒選人：跟內建基準比（文獻＋暫定）。選了人（從比賽影片建的選手範本）：跟他比，並列出他的特點。
//! 比較的是各外掛這次回報的關鍵數字（run_metrics），所以排在最後跑。

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::{TemplateFile, TEMPLATE_SCHEMA};
use bm_core::finding::{Advice, Finding, FindingKind, MetricLine, Stage};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use std::collections::BTreeMap;

pub const BASELINE: &str = include_str!("../baseline.json");

fn main() {
    plugin_main(run)
}

pub use bm_core::metrics::metric_label;

fn fmt(key: &str, v: f64) -> String {
    bm_core::metrics::fmt_metric(key, v)
}

/// 球種比例、進攻比例：說的是怎麼打，不是打得好不好。
fn is_style(key: &str) -> bool {
    key.starts_with("strokes.share.") || key == "strokes.attack_ratio"
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let metrics: BTreeMap<String, f64> = read_json(&job.require_path(kinds::RUN_METRICS)?)?;
    let tpl: TemplateFile = match job.input_path(kinds::TEMPLATES) {
        Some(p) => read_json(&p)?,
        None => serde_json::from_str(BASELINE).map_err(|e| format!("內建基準格式錯誤：{e}"))?,
    };
    if tpl.schema != TEMPLATE_SCHEMA {
        return Err(format!("範本格式 {} 不支援", tpl.schema));
    }
    // 每個指標：在範圍內、或差多少（以範圍寬度為單位）
    let mut gaps: Vec<(String, f64, f64, f64)> = Vec::new(); // (key, 你的值, 差距（同單位）, 標準化差距)
    let mut compared = 0u32;
    for (k, band) in &tpl.metrics {
        let Some(&v) = metrics.get(k) else { continue };
        if !v.is_finite() {
            continue;
        }
        compared += 1;
        let width = (band.hi - band.lo).abs().max(band.mean.abs() * 0.1).max(1e-3);
        let d = match band.better.as_deref() {
            Some("lower") => (v - band.hi).max(0.0),
            Some("higher") => (v - band.lo).min(0.0),
            _ => {
                if v > band.hi {
                    v - band.hi
                } else if v < band.lo {
                    v - band.lo
                } else {
                    0.0
                }
            }
        };
        if d != 0.0 {
            gaps.push((k.clone(), v, d, d.abs() / width));
        }
    }
    // 球種比例是打法，不是缺點：其他有差的先列，打法差異排後面
    gaps.sort_by(|a, b| is_style(&a.0).cmp(&is_style(&b.0)).then(b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal)));
    let mut findings = Vec::new();
    let who = if tpl.id == "baseline" { "基準".to_string() } else { format!("「{}」", tpl.name_zh) };
    if !gaps.is_empty() {
        let top: Vec<&(String, f64, f64, f64)> = gaps.iter().take(3).collect();
        let metrics_lines: Vec<MetricLine> = top
            .iter()
            .map(|(k, v, _, _)| {
                let b = &tpl.metrics[k];
                MetricLine {
                    label_zh: metric_label(k).map(|x| x.0.to_string()).unwrap_or(k.clone()),
                    value_zh: format!("你 {}，{who} {}（範圍 {}～{}）", fmt(k, *v), fmt(k, b.mean), fmt(k, b.lo), fmt(k, b.hi)),
                    band_zh: b.source_zh.clone(),
                }
            })
            .collect();
        let mut causes: Vec<String> = vec![format!("比了 {compared} 項，有 {} 項在範圍外；這裡列差最多的 {}", gaps.len(), top.len())];
        causes.extend(tpl.traits_zh.iter().take(3).map(|t| format!("{who}的特點：{t}")));
        let first = metric_label(&top[0].0).map(|x| x.0).unwrap_or("第一項");
        let style = is_style(&top[0].0);
        let cue = if style { format!("「{first}」是打法不同，不一定要改；先看自己是故意這樣打，還是被逼的") } else { format!("先只改「{first}」，其他的等它進到範圍再說") };
        let practice = if style { "到戰術建議挑一個現在就能練穩的打法，練習賽裡刻意用；兩週後再錄一次比較" } else { "看上面對應這一項的發現，照它的練習做；兩週後再錄一次比較" };
        findings.push(Finding {
            id: format!("template:{}", tpl.id),
            kind: FindingKind::Weakness,
            title_zh: format!("跟{who}比，差最多的是「{first}」"),
            situation_zh: format!("這次分析的整體數字 vs {who}"),
            metrics: metrics_lines,
            coverage: None,
            coverage_label_zh: None,
            causes_zh: causes,
            cue: Some(Advice { text_zh: cue, risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice { text_zh: practice.into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some(format!("「{first}」進到{who}的範圍")),
            clips: vec![],
            evidence: Evidence {
                claim: Claim::Consistent { k_consistent: gaps.len() as u32, n_seen: compared, effect_ratio: top[0].3 * 4.0 },
                n_unseen: 0,
                is_risk: false,
            },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 5,
        });
    }
    write_json(&job.out("findings.json"), &findings)?;
    let within = compared - gaps.len() as u32;
    let missing: Vec<&String> = tpl.metrics.keys().filter(|k| !metrics.get(*k).is_some_and(|v| v.is_finite())).collect();
    let mut res = PluginResult::ok()
        .message(format!("跟{who}比了 {compared} 項：{within} 項在範圍內、{} 項在範圍外", gaps.len()))
        .metric("template.compared", compared as f64)
        .metric("template.gaps", gaps.len() as f64);
    if gaps.is_empty() && !missing.is_empty() {
        // 比得到的都在範圍內，但有些數字這次沒有（例如步法沒跑）：不能說「都在範圍內」，上次的結論先標成過期
        res.unverifiable.push(format!("template:{}", tpl.id));
        res = res.message(format!("這次少了 {} 項數字（{}），沒辦法完整比較", missing.len(), missing.iter().map(|k| metric_label(k).map(|x| x.0).unwrap_or(k.as_str())).collect::<Vec<_>>().join("、")));
    }
    res.findings_file = Some("findings.json".into());
    Ok(res)
}
