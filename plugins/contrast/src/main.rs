//! 外掛：自己比自己（§10.7）。
//!
//! 結果品質必須跟被比較的指標無關（例如不能用「到位早晚」當好壞，再拿去比第一步），
//! 否則一定比得出差異。所以這裡只吃外部的結果標註（之後由球軌跡產生）。

use bm_core::contract::Outcome;
use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::{FirstStepsFile, OutcomesFile, SplitStepsFile};
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::obs::{Obs, SeenStats, Unseen};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use bm_core::time::TimeUs;

fn main() {
    plugin_main(run)
}

struct Row {
    opp_t: TimeUs,
    good: bool,
    vals: [Obs<f64>; 2],
}

struct Metric {
    key: &'static str,
    label: &'static str,
    phase: u32,
    sigma: f64,
    higher_is_better: bool,
    percent: bool,
}

const METRICS: [Metric; 2] = [
    Metric { key: "split", label: "對手出手時有墊步", phase: 0, sigma: 0.05, higher_is_better: true, percent: true },
    Metric { key: "first", label: "第一步啟動", phase: 1, sigma: 0.03, higher_is_better: false, percent: false },
];

struct Contrast {
    m: usize,
    good: SeenStats,
    bad: SeenStats,
    effect: f64,
    k_consistent: u32,
    n_unseen: u32,
}

/// 第一步的觀察期（跟步法外掛 `FirstStepParams::default().horizon_s` 相同）
const NO_STEP_DELAY_S: f64 = 1.0;

fn run(job: &Job) -> Result<PluginResult, String> {
    let fs: FirstStepsFile = read_json(&job.require_path(kinds::FIRST_STEPS)?)?;
    let oc: OutcomesFile = read_json(&job.require_path(kinds::OUTCOMES)?)?;
    let ss: Option<SplitStepsFile> = job.input_path(kinds::SPLIT_STEPS).map(|p| read_json(&p)).transpose()?;
    let me = fs.me;
    let mut rows = Vec::new();
    let mut no_hit = 0u32;
    for it in &fs.items {
        // 結果標註只對到「你這一拍」；沒有你的擊球時間就不猜
        let Some(anchor) = it.my_hit_t else {
            no_hit += 1;
            continue;
        };
        let label = oc
            .labels
            .iter()
            .filter(|l| l.track == me && (l.t_us - anchor).abs() <= 600_000)
            .min_by_key(|l| (l.t_us - anchor).abs())
            .map(|l| l.outcome);
        let Some(outcome) = label else { continue };
        let first = match it.first {
            Obs::Seen(Some(i)) => Obs::Seen(i.delay_s),
            // 看得到、但整段觀察期（1 秒）都沒出發：是「站著沒動」，不是「看不到」。
            // 記成觀察期的長度（真正的延遲只會更長，所以這是保守的數字），照樣列入比較
            Obs::Seen(None) => Obs::Seen(NO_STEP_DELAY_S),
            Obs::Unseen(r) => Obs::Unseen(r),
        };
        let split = match ss.as_ref().and_then(|s| s.items.iter().find(|x| x.idx == it.idx)) {
            Some(x) => match x.split {
                Obs::Seen(Some(_)) => Obs::Seen(1.0),
                Obs::Seen(None) => Obs::Seen(0.0),
                Obs::Unseen(r) => Obs::Unseen(r),
            },
            None => Obs::Unseen(Unseen::NoData),
        };
        rows.push(Row { opp_t: it.opp_hit_t, good: outcome == Outcome::Good, vals: [split, first] });
    }
    let n_good = rows.iter().filter(|r| r.good).count();
    let n_bad = rows.len() - n_good;
    if n_good == 0 || n_bad == 0 {
        write_json(&job.out("findings.json"), &Vec::<Finding>::new())?;
        let mut r = PluginResult::ok().message(format!("有標註的接球：好 {n_good}、壞 {n_bad}；兩組都要有才能比"));
        if no_hit > 0 {
            r = r.message(format!("{no_hit} 次接球找不到你的擊球時間，結果不猜、不列入比較"));
        }
        r.findings_file = Some("findings.json".into());
        return Ok(r);
    }

    let mut contrasts = Vec::new();
    for (mi, m) in METRICS.iter().enumerate() {
        let g: Vec<Obs<f64>> = rows.iter().filter(|r| r.good).map(|r| r.vals[mi]).collect();
        let b: Vec<Obs<f64>> = rows.iter().filter(|r| !r.good).map(|r| r.vals[mi]).collect();
        let (gs, bs) = (SeenStats::of(g.iter()), SeenStats::of(b.iter()));
        if gs.n_seen == 0 || bs.n_seen == 0 {
            continue;
        }
        let diff = bs.mean - gs.mean;
        let worse = if m.higher_is_better { diff < 0.0 } else { diff > 0.0 };
        if !worse {
            continue;
        }
        let ng = gs.n_seen as f64;
        let nb = bs.n_seen as f64;
        let se = (gs.sd.powi(2) / ng + bs.sd.powi(2) / nb + m.sigma.powi(2) * (1.0 / ng + 1.0 / nb)).sqrt();
        let effect = diff.abs() / se.max(1e-9);
        let k_consistent = b
            .iter()
            .filter_map(|o| o.get())
            .filter(|x| if m.higher_is_better { *x < gs.mean } else { *x > gs.mean })
            .count() as u32;
        let n_unseen = rows.iter().filter(|r| !r.vals[mi].is_seen()).count() as u32;
        contrasts.push(Contrast { m: mi, good: gs, bad: bs, effect, k_consistent, n_unseen });
    }
    contrasts.retain(|c| c.effect >= 1.0);
    contrasts.sort_by_key(|c| METRICS[c.m].phase);

    let mut findings = Vec::new();
    if let Some(root) = contrasts.first() {
        let m = &METRICS[root.m];
        let fmtv = |mm: &Metric, s: &SeenStats| if mm.percent { format!("{:.0}%", s.mean * 100.0) } else { format!("{:.2} s", s.mean) };
        let title = if m.percent {
            format!("你打得好的球，對手出手時有墊步的比例 {}；打不好的只有 {}", fmtv(m, &root.good), fmtv(m, &root.bad))
        } else {
            format!("你打得好的球，第一步比打不好的早 {:.2} 秒", root.bad.mean - root.good.mean)
        };
        let mut metrics = vec![MetricLine {
            label_zh: m.label.into(),
            value_zh: format!("好球 {}（{} 次）／壞球 {}（{} 次）", fmtv(m, &root.good), root.good.n_seen, fmtv(m, &root.bad), root.bad.n_seen),
            band_zh: Some(format!("差異是誤差的 {:.1} 倍", root.effect)),
        }];
        let mut causes = vec![format!("時序上最早出現差異的是「{}」，所以先改它", m.label)];
        for c in contrasts.iter().skip(1) {
            let mm = &METRICS[c.m];
            metrics.push(MetricLine {
                label_zh: format!("後果：{}", mm.label),
                value_zh: format!("好球 {}／壞球 {}", fmtv(mm, &c.good), fmtv(mm, &c.bad)),
                band_zh: None,
            });
            causes.push(format!("「{}」的差異很可能是它造成的", mm.label));
        }
        let cue = if m.percent { "「照你打得好的那幾球：對手出手時先墊一步」" } else { "「照你打得好的那幾球：球一離拍就出發」" };
        let target = if m.percent {
            "墊步出現率接近你好球的水準（≥80%）".to_string()
        } else {
            format!("第一步接近你好球的平均（≤{:.2} s）", root.good.mean)
        };
        let mut clips: Vec<ClipRef> = rows
            .iter()
            .filter(|r| !r.good)
            .filter(|r| r.vals[root.m].get().is_some_and(|x| if m.higher_is_better { x < root.good.mean } else { x > root.good.mean }))
            .take(4)
            .map(|r| ClipRef { t_us: r.opp_t, note_zh: Some("壞球".into()) })
            .collect();
        if let Some(best) = rows.iter().find(|r| r.good && r.vals[root.m].is_seen()) {
            clips.push(ClipRef { t_us: best.opp_t, note_zh: Some("你的好球，示範用".into()) });
        }
        findings.push(Finding {
            id: format!("contrast:{}", m.key),
            kind: FindingKind::BadHabit,
            title_zh: title,
            situation_zh: format!("同一情境（對手出手 → 你接球），好球 {n_good} 次、壞球 {n_bad} 次；情境還沒細分（需要球軌跡）"),
            metrics,
            coverage: None,
            coverage_label_zh: None,
            causes_zh: causes,
            cue: Some(Advice { text_zh: cue.into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice { text_zh: "先看你自己好球的示範片（雙骨架），再做隨機方向啟動 20 次".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some(target),
            clips,
            evidence: Evidence {
                claim: Claim::Consistent { k_consistent: root.k_consistent, n_seen: root.bad.n_seen, effect_ratio: root.effect },
                n_unseen: root.n_unseen,
                is_risk: false,
            },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: m.phase,
        });
    }
    write_json(&job.out("findings.json"), &findings)?;
    let mut r = PluginResult::ok().message(format!(
        "有標註的接球：好 {n_good}、壞 {n_bad}；顯著差異 {} 項{}",
        contrasts.len(),
        contrasts.first().map(|c| format!("，最上游是「{}」", METRICS[c.m].label)).unwrap_or_default()
    ));
    if no_hit > 0 {
        r = r.message(format!("{no_hit} 次接球找不到你的擊球時間，結果不猜、不列入比較"));
    }
    r.findings_file = Some("findings.json".into());
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::contract::LabelRec;
    use bm_core::files::{FirstStepInfo, FirstStepRec};
    use bm_core::signal::SignalEntry;

    fn entry(kind: &str, file: &std::path::Path) -> (String, SignalEntry) {
        (kind.to_string(), SignalEntry { kind: kind.into(), file: file.to_string_lossy().into_owned(), quality: 1.0, coverage: 1.0, n: 1, producer: "test".into(), note_zh: None, deps: Vec::new() })
    }

    #[test]
    fn receives_without_my_hit_time_are_not_matched_to_outcomes() {
        let d = std::env::temp_dir().join(format!("bm-contrast-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(d.join("out")).unwrap();
        // 6 次接球：前 3 次有你的擊球時間（好球），後 3 次沒有（漏接）；
        // 後 3 次「對手擊球 + 1 秒」的地方剛好有壞球標註——以前會被硬配上，現在不能
        let mut items = Vec::new();
        let mut labels = Vec::new();
        for i in 0..6u32 {
            let opp = 10_000_000 + i as i64 * 5_000_000;
            let mine = (i < 3).then_some(opp + 700_000);
            items.push(FirstStepRec { idx: i, opp_hit_t: opp, my_hit_t: mine, first: Obs::Seen(Some(FirstStepInfo { start_t: opp + 200_000, delay_s: 0.2, court_units: true })) });
            match mine {
                Some(m) => labels.push(LabelRec { t_us: m, track: 1, outcome: Outcome::Good, note: None }),
                None => labels.push(LabelRec { t_us: opp + 1_000_000, track: 1, outcome: Outcome::Bad, note: None }),
            }
        }
        let fsp = d.join("first_steps.json");
        let ocp = d.join("outcomes.json");
        write_json(&fsp, &FirstStepsFile { me: 1, items }).unwrap();
        write_json(&ocp, &OutcomesFile { labels }).unwrap();
        let job = Job {
            protocol: 1,
            plugin: "contrast".into(),
            project_dir: d.to_string_lossy().into_owned(),
            out_dir: d.join("out").to_string_lossy().into_owned(),
            inputs: [entry(kinds::FIRST_STEPS, &fsp), entry(kinds::OUTCOMES, &ocp)].into_iter().collect(),
            params: serde_json::Value::Null,
        };
        let res = run(&job).unwrap();
        let msg = res.messages_zh.join("｜");
        assert!(msg.contains("好 3、壞 0"), "沒有擊球時間的接球不能配到壞球標註：{msg}");
        assert!(msg.contains("3 次接球找不到你的擊球時間"), "{msg}");
    }

    #[test]
    fn standing_still_is_seen_as_no_step_not_unseen() {
        let d = std::env::temp_dir().join(format!("bm-contrast-still-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(d.join("out")).unwrap();
        // 好球 3 次 0.2 秒出發；壞球 3 次都站著沒動（看得到、沒出發）
        let mut items = Vec::new();
        let mut labels = Vec::new();
        for i in 0..6u32 {
            let opp = 10_000_000 + i as i64 * 5_000_000;
            let mine = opp + 700_000;
            let first = if i < 3 { Obs::Seen(Some(FirstStepInfo { start_t: opp + 200_000, delay_s: 0.2, court_units: true })) } else { Obs::Seen(None) };
            items.push(FirstStepRec { idx: i, opp_hit_t: opp, my_hit_t: Some(mine), first });
            labels.push(LabelRec { t_us: mine, track: 1, outcome: if i < 3 { Outcome::Good } else { Outcome::Bad }, note: None });
        }
        let fsp = d.join("first_steps.json");
        let ocp = d.join("outcomes.json");
        write_json(&fsp, &FirstStepsFile { me: 1, items }).unwrap();
        write_json(&ocp, &OutcomesFile { labels }).unwrap();
        let job = Job {
            protocol: 1,
            plugin: "contrast".into(),
            project_dir: d.to_string_lossy().into_owned(),
            out_dir: d.join("out").to_string_lossy().into_owned(),
            inputs: [entry(kinds::FIRST_STEPS, &fsp), entry(kinds::OUTCOMES, &ocp)].into_iter().collect(),
            params: serde_json::Value::Null,
        };
        run(&job).unwrap();
        let fs: Vec<Finding> = read_json(&d.join("out").join("findings.json")).unwrap();
        assert!(fs.iter().any(|f| f.title_zh.contains("第一步")), "站著沒動的壞球要列入比較，不能整個指標消失");
        assert!(fs.iter().all(|f| f.evidence.n_unseen == 0), "站著沒動不算看不到");
    }
}
