//! 外掛：球風與戰術。
//!
//! 只用可信的球種（3D 分類）：
//! - 分區正反手：例如後場左側（反手區）你多半用反手還是繞頭頂用正手
//! - 回球太固定：同一區的回球選擇集中在一種，對手容易預判
//! - 攻守比例：殺、切、網前、推 vs 高遠、挑、平抽

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::StrokeTypesFile;
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use std::collections::BTreeMap;

fn main() {
    plugin_main(run)
}

fn entropy(counts: &BTreeMap<String, u32>) -> f64 {
    let n: u32 = counts.values().sum();
    if n == 0 {
        return 0.0;
    }
    -counts.values().filter(|c| **c > 0).map(|c| { let p = *c as f64 / n as f64; p * p.log2() }).sum::<f64>()
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let st: StrokeTypesFile = read_json(&job.require_path(kinds::STROKE_TYPES)?)?;
    let me = st.me.ok_or("還沒指定哪個是你")?;
    let mine: Vec<_> = st.strokes.iter().filter(|r| r.hitter == Some(me) && r.stroke != "unknown" && r.conf >= 0.6).collect();
    let n = mine.len() as u32;
    let mut findings = Vec::new();

    // 後場左右的正反手
    let rear_l: Vec<_> = mine.iter().filter(|r| r.from_zone_zh.as_deref() == Some("後場左")).collect();
    let rl_bh = rear_l.iter().filter(|r| r.hand.as_deref() == Some("backhand")).count() as u32;
    let rl_n = rear_l.iter().filter(|r| r.hand.is_some()).count() as u32;
    if rl_n >= 3 && rl_bh * 2 > rl_n {
        findings.push(Finding {
            id: "tactics:rear_backhand".into(),
            kind: FindingKind::BadHabit,
            title_zh: format!("後場左側（反手區）你 {rl_bh}/{rl_n} 次用反手回球"),
            situation_zh: "球被打到你的後場左側".into(),
            metrics: vec![
                MetricLine { label_zh: "反手".into(), value_zh: format!("{rl_bh}/{rl_n} 次"), band_zh: None },
                MetricLine {
                    label_zh: "這幾拍回什麼".into(),
                    value_zh: rear_l.iter().filter(|r| r.hand.as_deref() == Some("backhand")).map(|r| r.label_zh.clone()).collect::<Vec<_>>().join("、"),
                    band_zh: None,
                },
            ],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec![
                "後場反手通常回球變化少、力量小，對手會專攻這一角".into(),
                "常見原因：到位慢、來不及繞到球後面用頭頂正手".into(),
            ],
            cue: Some(Advice { text_zh: "「先退兩步到球的後面，能繞頭頂就用正手」".into(), risk: MisuseRisk::Medium, safety: false }),
            practice: Some(Advice { text_zh: "餵球到後場左側 20 球：前 10 球只准頭頂繞正手、後 10 球自由選；錄後方高位比較到位時間".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some("後場左側能用頭頂正手的球至少一半用正手（暫定）".into()),
            clips: rear_l.iter().filter(|r| r.hand.as_deref() == Some("backhand")).take(5).map(|r| ClipRef { t_us: r.t_us - 800_000, note_zh: Some(format!("反手{}", r.label_zh)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: rl_bh, n_seen: rl_n, p0: 0.5 }, n_unseen: 0, is_risk: false },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 2,
        });
    }

    // 後場回球太固定
    let rear: Vec<_> = mine.iter().filter(|r| r.from_zone_zh.as_deref().is_some_and(|z| z.starts_with("後場"))).collect();
    let mut rear_mix: BTreeMap<String, u32> = BTreeMap::new();
    for r in &rear {
        *rear_mix.entry(r.label_zh.clone()).or_default() += 1;
    }
    let rear_n = rear.len() as u32;
    let ent = entropy(&rear_mix);
    if let Some((top, &c)) = rear_mix.iter().max_by_key(|x| x.1) {
        if rear_n >= 5 && c as f64 / rear_n as f64 >= 0.6 {
            findings.push(Finding {
                id: "tactics:rear_predictable".into(),
                kind: FindingKind::Weakness,
                title_zh: format!("後場回球太固定：{c}/{rear_n} 次都是{top}"),
                situation_zh: "你在後場擊球".into(),
                metrics: vec![MetricLine {
                    label_zh: "後場回球分布".into(),
                    value_zh: rear_mix.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join("、"),
                    band_zh: Some(format!("變化度 {ent:.2}（越高越難預判）")),
                }],
                coverage: None,
                coverage_label_zh: None,
                causes_zh: vec!["對手看你的站位就能先動，你的進攻壓力出不來".into()],
                cue: Some(Advice { text_zh: "「同一個準備動作，最後一刻才決定殺、切或高遠」".into(), risk: MisuseRisk::Medium, safety: false }),
                practice: Some(Advice { text_zh: "後場定點 30 球：教練喊口令才決定回哪一種，準備動作要一樣".into(), risk: MisuseRisk::Low, safety: false }),
                target_zh: Some("後場同一種回球不超過一半（暫定）".into()),
                clips: rear.iter().take(5).map(|r| ClipRef { t_us: r.t_us - 800_000, note_zh: Some(r.label_zh.clone()) }).collect(),
                evidence: Evidence { claim: Claim::RateAbove { k_bad: c, n_seen: rear_n, p0: 0.5 }, n_unseen: 0, is_risk: false },
                decision: None,
                stage: Stage::Deep,
                producer: String::new(),
                upstream_rank: 3,
            });
        }
    }

    let attack = mine.iter().filter(|r| matches!(r.stroke.as_str(), "smash" | "drop" | "net" | "push")).count() as f64 / n.max(1) as f64;
    let bh_all = mine.iter().filter(|r| r.hand.as_deref() == Some("backhand")).count() as f64 / mine.iter().filter(|r| r.hand.is_some()).count().max(1) as f64;
    write_json(&job.out("findings.json"), &findings)?;
    let mut res = PluginResult::ok()
        .message(format!("分析你的 {n} 拍：進攻 {:.0}%、反手 {:.0}%；後場 {rear_n} 拍（變化度 {ent:.2}）", attack * 100.0, bh_all * 100.0))
        .metric("tactics.attack_ratio", attack)
        .metric("tactics.rear_left_backhand_rate", if rl_n > 0 { rl_bh as f64 / rl_n as f64 } else { f64::NAN })
        .metric("tactics.rear_shot_entropy", ent);
    res.findings_file = Some("findings.json".into());
    Ok(res)
}
