//! 戰術庫：五個項目（男單、女單、男雙、女雙、混雙）的戰術、怎麼打得穩、依據，以及依你的數字排順序。
//!
//! - `data/tactics.json`：戰術本體（人寫的）。球場動畫也在裡面，用固定的位置代號，不是影片。
//! - `data/pro_reference.json`：職業比賽的統計（`tools/refdata/build_reference.py` 產生，只有統計、沒有逐拍原始資料）。
//!
//! 排順序的原則：量到的數字只決定「現在練到哪」，不決定戰術好不好；超過目前能力的照樣列出來，寫明還差什麼。

use crate::projectops::{self, TEMPLATE_FILE};
use bm_core::files::{MetricBand, TemplateFile};
use bm_core::metrics::{fmt_metric, metric_label};
use bm_core::plugin::write_json_safe;
use bm_core::project::{Discipline, PROJECT_FILE};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

pub const TACTICS_JSON: &str = include_str!("../data/tactics.json");
pub const REFERENCE_JSON: &str = include_str!("../data/pro_reference.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Library {
    pub schema: String,
    pub note_zh: String,
    pub phases: Vec<Named>,
    pub disciplines: Vec<DisciplineInfo>,
    pub gates: BTreeMap<String, Gate>,
    pub sources: BTreeMap<String, Source>,
    pub tactics: Vec<Tactic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Named {
    pub id: String,
    pub name_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisciplineInfo {
    pub id: Discipline,
    pub name_zh: String,
    pub baseline: String,
}

/// 用得到的身體條件：對應到一個量得到的數字。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gate {
    pub metric: String,
    /// min（至少）／max（最多）
    pub op: String,
    pub train_zh: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tactic {
    pub id: String,
    pub name_zh: String,
    pub disciplines: Vec<Discipline>,
    pub phase: String,
    /// 1 基礎／2 進階／3 高手
    pub level: u8,
    pub goal_zh: String,
    pub when_zh: String,
    pub steps_zh: Vec<String>,
    /// 怎麼打得穩
    pub stable_zh: Vec<String>,
    pub fallback_zh: String,
    pub risk_zh: String,
    pub drill_zh: String,
    /// 量不到的部分自己測：做到幾成再拿去比賽用
    pub test_zh: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roles_zh: Option<String>,
    pub needs: Vec<Need>,
    pub evidence: TacticEvidence,
    pub play: Play,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Need {
    pub gate: String,
    pub value: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TacticEvidence {
    /// data（職業逐拍資料）／literature（文獻、教材）／coaching（教練共識，沒有找到數字）
    pub grade: String,
    /// 職業統計裡對應的打法
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_zh: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Play {
    pub start: BTreeMap<String, String>,
    pub shots: Vec<Shot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
    /// 對手左手持拍
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opp_left: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shot {
    pub by: String,
    pub kind: String,
    pub to: String,
    pub say_zh: String,
    #[serde(default, rename = "move", skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: BTreeMap<String, String>,
}

pub fn library() -> &'static Library {
    static L: OnceLock<Library> = OnceLock::new();
    L.get_or_init(|| serde_json::from_str(TACTICS_JSON).expect("戰術庫格式錯誤"))
}

pub fn reference() -> &'static serde_json::Value {
    static R: OnceLock<serde_json::Value> = OnceLock::new();
    R.get_or_init(|| serde_json::from_str(REFERENCE_JSON).expect("職業統計格式錯誤"))
}

// ── 項目基準（跟誰比） ─────────────────────────────

pub fn baseline_id(d: Discipline) -> String {
    format!("baseline-{}", d.code())
}

/// 這個項目的職業基準：球種比例換成真的職業統計；步法、發力、落地這些跟項目無關，沿用內建基準。
pub fn baseline(d: Discipline) -> TemplateFile {
    let mut t = crate::templates::baseline();
    let r = reference();
    let shares: BTreeMap<String, MetricBand> = serde_json::from_value(r["shares"][d.code()].clone()).expect("職業統計缺這個項目");
    let source = if d.is_doubles() {
        "DShuttleNet 論文（2026）表 5 的職業雙打球種比例；範圍是 ±10 個百分點的容許值".to_string()
    } else {
        format!("ShuttleSet、ShuttleSet22：{} 場職業{}，每位選手每場的第 10–90 百分位", r["rallies"][d.code()]["matches"], d.name_zh())
    };
    for (k, mut b) in shares {
        b.source_zh = Some(source.clone());
        b.better = t.metrics.get(&k).and_then(|x| x.better.clone());
        t.metrics.insert(k, b);
    }
    t.id = baseline_id(d);
    t.name_zh = format!("{}職業基準", d.name_zh());
    t.description_zh = "球種比例來自職業比賽的統計；步法、發力、落地沿用內建基準。球種比例是打法，不是分數。".into();
    t.sources.extend(r["sources"].as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)));
    t
}

/// 選打哪一種。沒有自己選過範本時，比較對象跟著換成那個項目的職業基準；選過選手範本就不動。
pub fn set_discipline(dir: &Path, d: Option<Discipline>) -> Result<bool, String> {
    projectops::ensure_not_running(dir)?;
    let mut pf = projectops::load(dir)?;
    pf.discipline = d;
    let built_in = |t: &str| t == "baseline" || Discipline::ALL.iter().any(|&d| baseline_id(d) == t);
    let own_choice = pf.template.as_deref().is_some_and(|t| !built_in(t));
    let next = d.map(baseline_id);
    let changed = !own_choice && pf.template != next;
    if changed {
        if let Some(d) = d {
            write_json_safe(&dir.join(TEMPLATE_FILE), &baseline(d))?;
        }
        pf.template = next;
    }
    write_json_safe(&dir.join(PROJECT_FILE), &pf)?;
    Ok(changed)
}

// ── 依你的數字排順序 ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StageNow {
    /// 現在就能練穩
    Now,
    /// 差一點
    Next,
    /// 超過目前的能力（還是列出來）
    Beyond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Ok,
    Short,
    Unmeasured,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub gate: String,
    pub label_zh: String,
    pub need_zh: String,
    pub value_zh: Option<String>,
    pub state: CheckState,
}

#[derive(Debug, Clone, Serialize)]
pub struct Advice {
    pub id: String,
    pub stage: StageNow,
    pub checks: Vec<Check>,
}

/// 補上哪一項，能往前推幾個戰術。
#[derive(Debug, Clone, Serialize)]
pub struct Unlock {
    pub gate: String,
    pub label_zh: String,
    pub value_zh: String,
    pub train_zh: String,
    pub n: usize,
    pub names_zh: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub discipline: Discipline,
    /// 有沒有量到任何一項條件；沒有的話只能照難度排
    pub measured: bool,
    pub items: Vec<Advice>,
    pub unlock: Vec<Unlock>,
}

fn check(lib: &Library, n: &Need, m: &BTreeMap<String, f64>, fixed: Option<&str>) -> Check {
    let g = &lib.gates[&n.gate];
    let v = m.get(&g.metric).copied().filter(|v| v.is_finite());
    let max = g.op == "max";
    let state = match v {
        _ if fixed == Some(n.gate.as_str()) => CheckState::Ok,
        None => CheckState::Unmeasured,
        Some(v) if (max && v <= n.value + 1e-9) || (!max && v >= n.value - 1e-9) => CheckState::Ok,
        Some(_) => CheckState::Short,
    };
    Check {
        gate: n.gate.clone(),
        label_zh: metric_label(&g.metric).map(|x| x.0).unwrap_or(&g.metric).to_string(),
        need_zh: format!("{}{}", fmt_metric(&g.metric, n.value), if max { "以內" } else { "以上" }),
        value_zh: v.map(|v| fmt_metric(&g.metric, v)),
        state,
    }
}

fn stage(level: u8, checks: &[Check]) -> StageNow {
    let short = checks.iter().filter(|c| c.state == CheckState::Short).count();
    let unknown = checks.iter().filter(|c| c.state == CheckState::Unmeasured).count();
    match (level, short, unknown) {
        (1, 0, _) => StageNow::Now,
        (1, _, _) => StageNow::Next,
        // 進階：條件都量到、都夠，才說現在能用；量不到的不能當成夠
        (2, 0, 0) if !checks.is_empty() => StageNow::Now,
        (2, 0 | 1, _) => StageNow::Next,
        (3, 0, 0) if !checks.is_empty() => StageNow::Next,
        _ => StageNow::Beyond,
    }
}

pub fn plan(d: Discipline, metrics: &BTreeMap<String, f64>) -> Plan {
    let lib = library();
    let ts: Vec<&Tactic> = lib.tactics.iter().filter(|t| t.disciplines.contains(&d)).collect();
    let judge = |t: &Tactic, fixed: Option<&str>| {
        let cs: Vec<Check> = t.needs.iter().map(|n| check(lib, n, metrics, fixed)).collect();
        (stage(t.level, &cs), cs)
    };
    let mut rows: Vec<(StageNow, u8, usize, Advice)> = ts
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let (stage, checks) = judge(t, None);
            (stage, t.level, i, Advice { id: t.id.clone(), stage, checks })
        })
        .collect();
    rows.sort_by_key(|r| (r.0, r.1, r.2));
    let mut unlock = Vec::new();
    for (gid, g) in &lib.gates {
        let short = ts.iter().any(|t| judge(t, None).1.iter().any(|c| c.gate == *gid && c.state == CheckState::Short));
        if !short {
            continue;
        }
        let ups: Vec<&&Tactic> = ts.iter().filter(|t| judge(t, Some(gid)).0 < judge(t, None).0).collect();
        if ups.is_empty() {
            continue;
        }
        unlock.push(Unlock {
            gate: gid.clone(),
            label_zh: metric_label(&g.metric).map(|x| x.0).unwrap_or(&g.metric).to_string(),
            value_zh: metrics.get(&g.metric).map(|v| fmt_metric(&g.metric, *v)).unwrap_or_default(),
            train_zh: g.train_zh.clone(),
            n: ups.len(),
            names_zh: ups.iter().take(3).map(|t| t.name_zh.clone()).collect(),
        });
    }
    unlock.sort_by_key(|u| std::cmp::Reverse(u.n));
    let measured = lib.gates.values().any(|g| metrics.get(&g.metric).is_some_and(|v| v.is_finite()));
    Plan { discipline: d, measured, items: rows.into_iter().map(|r| r.3).collect(), unlock }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const SPOTS: &[&str] = &[
        "nf", "nc", "nb", "ff", "fc", "fb", "mf", "mc", "mb", "rf", "rc", "rb", "df", "db", "hf", "hb", "base", "front", "back", "sv", "sr", "st", "sw", "sl",
    ];

    fn ours(p: &str) -> bool {
        p == "A" || p == "B"
    }

    fn spot_ok(p: &str, own_side: bool) -> bool {
        if own_side { SPOTS.contains(&p) } else { p.strip_prefix('o').is_some_and(|x| SPOTS.contains(&x)) }
    }

    /// 五個項目、每一種處境都要有戰術；單打沒有「站位與分工」。每個項目三種難度都有。
    #[test]
    fn every_discipline_covers_every_phase_and_level() {
        let lib = library();
        assert_eq!(lib.schema, "bmcoach.tactics/1");
        assert_eq!(lib.disciplines.iter().map(|d| d.id).collect::<Vec<_>>(), Discipline::ALL);
        for d in Discipline::ALL {
            for p in &lib.phases {
                let n = lib.tactics.iter().filter(|t| t.disciplines.contains(&d) && t.phase == p.id).count();
                assert_eq!(n == 0, !d.is_doubles() && p.id == "team", "{} {}：{n} 個", d.name_zh(), p.name_zh);
            }
            for lv in 1..=3 {
                assert!(lib.tactics.iter().any(|t| t.disciplines.contains(&d) && t.level == lv), "{} 沒有難度 {lv}", d.name_zh());
            }
        }
    }

    /// 每個戰術：編號不重複、怎麼打得穩和失手的退路都有寫、門檻對應到量得到的數字、依據查得到出處。
    #[test]
    fn tactics_are_complete_and_traceable() {
        let lib = library();
        let r = reference();
        let mut ids = BTreeSet::new();
        for t in &lib.tactics {
            assert!(ids.insert(&t.id), "{} 重複", t.id);
            assert!((1..=3).contains(&t.level), "{}", t.id);
            assert!(lib.phases.iter().any(|p| p.id == t.phase), "{} 的處境 {} 不存在", t.id, t.phase);
            assert!(t.steps_zh.len() >= 3 && t.stable_zh.len() >= 2, "{}", t.id);
            for s in [&t.goal_zh, &t.when_zh, &t.fallback_zh, &t.risk_zh, &t.drill_zh, &t.test_zh] {
                assert!(!s.trim().is_empty(), "{} 有空白欄位", t.id);
            }
            for n in &t.needs {
                let g = lib.gates.get(&n.gate).unwrap_or_else(|| panic!("{} 的條件 {} 不存在", t.id, n.gate));
                assert!(metric_label(&g.metric).is_some() && ["min", "max"].contains(&g.op.as_str()), "{}", n.gate);
            }
            let e = &t.evidence;
            match e.grade.as_str() {
                "data" => assert!(!e.keys.is_empty(), "{} 說有資料，但沒有寫是哪一項", t.id),
                "literature" => assert!(!e.sources.is_empty() && e.note_zh.is_some(), "{} 說有文獻，但沒有出處或內容", t.id),
                "coaching" => {}
                g => panic!("{} 的依據等級 {g} 不認得", t.id),
            }
            for k in &e.keys {
                assert!(t.disciplines.iter().all(|d| !d.is_doubles()), "{}：單打的統計不能當雙打的依據", t.id);
                assert!(r["patterns"][k]["ms"]["n"].as_u64().is_some_and(|n| n >= 20), "{} 的統計 {k} 不存在或太少", t.id);
            }
            for s in &e.sources {
                assert!(lib.sources.contains_key(s), "{} 的出處 {s} 不存在", t.id);
            }
        }
    }

    /// 動畫：人數對、位置代號都認得、球一定打到另一邊、兩邊輪流擊球。
    #[test]
    fn plays_are_physically_possible() {
        for t in &library().tactics {
            let p = &t.play;
            let who: Vec<&str> = p.start.keys().map(String::as_str).collect();
            let doubles = t.disciplines[0].is_doubles();
            assert_eq!(who, if doubles { vec!["A", "B", "X", "Y"] } else { vec!["A", "X"] }, "{}", t.id);
            assert!(t.disciplines.iter().all(|d| d.is_doubles() == doubles), "{} 單雙打混在一起", t.id);
            assert!(p.shots.len() >= 2, "{}", t.id);
            for (k, v) in &p.start {
                assert!(spot_ok(v, ours(k)), "{} 起始位置 {k}:{v}", t.id);
            }
            let mut prev: Option<&str> = None;
            for (i, s) in p.shots.iter().enumerate() {
                assert!(p.start.contains_key(&s.by), "{} 第 {} 拍", t.id, i + 1);
                assert!(spot_ok(&s.to, !ours(&s.by)), "{} 第 {} 拍落點 {}", t.id, i + 1, s.to);
                assert!(prev.is_none_or(|q| ours(q) != ours(&s.by)), "{} 第 {} 拍同一邊連打兩次", t.id, i + 1);
                assert!(s.kind.starts_with("serve") == (t.phase == "serve" || t.phase == "receive" || t.phase == "score") || i > 0 || !s.kind.starts_with("serve"), "{}", t.id);
                assert!(s.kind.starts_with("serve_") || ["smash", "clear", "drop", "lift", "net", "drive", "push"].contains(&s.kind.as_str()), "{} {}", t.id, s.kind);
                for (k, v) in &s.moves {
                    assert!(p.start.contains_key(k) && spot_ok(v, ours(k)), "{} 第 {} 拍移動 {k}:{v}", t.id, i + 1);
                }
                prev = Some(&s.by);
            }
        }
    }

    fn m(v: &[(&str, f64)]) -> BTreeMap<String, f64> {
        v.iter().map(|(k, x)| (k.to_string(), *x)).collect()
    }

    fn stage_of(p: &Plan, id: &str) -> StageNow {
        p.items.iter().find(|a| a.id == id).unwrap().stage
    }

    #[test]
    fn plan_lists_everything_and_never_hides_what_is_too_hard() {
        for d in Discipline::ALL {
            let all = library().tactics.iter().filter(|t| t.disciplines.contains(&d)).count();
            for metrics in [m(&[]), m(&[("footwork.split_rate", 0.2), ("footwork.first_step_s", 0.6)])] {
                let p = plan(d, &metrics);
                assert_eq!(p.items.len(), all);
                assert!(p.items.iter().any(|a| a.stage == StageNow::Beyond), "超過能力的也要列出來");
                assert!(p.items.windows(2).all(|w| w[0].stage <= w[1].stage));
            }
        }
    }

    /// 不管多弱，每個項目都要有幾個「現在就能練穩」的：靠選擇打得穩、不靠跑得快的基礎戰術不設身體條件。
    #[test]
    fn there_is_always_something_to_practice_now() {
        let worst = m(&[("footwork.split_rate", 0.0), ("footwork.first_step_s", 2.0), ("kinetic.sequence_ok_rate", 0.0), ("racket.contact_forward_m", -0.5), ("landing.valgus_events", 9.0), ("tactics.rear_left_backhand_rate", 1.0)]);
        for d in Discipline::ALL {
            let p = plan(d, &worst);
            assert!(p.items.iter().filter(|a| a.stage == StageNow::Now).count() >= 3, "{}", d.name_zh());
            assert!(!p.unlock.is_empty(), "{}", d.name_zh());
        }
    }

    #[test]
    fn unmeasured_is_never_treated_as_good_enough() {
        // 什麼都沒量到：基礎的可以練；進階的不能說「現在就能用」，高手的列在超過能力
        let p = plan(Discipline::Ms, &m(&[]));
        assert!(!p.measured && p.unlock.is_empty());
        assert_eq!(stage_of(&p, "s-net-control"), StageNow::Now);
        assert_eq!(stage_of(&p, "s-smash-straight-net"), StageNow::Next);
        assert_eq!(stage_of(&p, "s-smash-cross"), StageNow::Beyond);
        // 量到了、都夠
        let good = m(&[("footwork.split_rate", 0.95), ("footwork.first_step_s", 0.25), ("kinetic.sequence_ok_rate", 0.95), ("racket.contact_forward_m", 0.3)]);
        let p = plan(Discipline::Ms, &good);
        assert_eq!(stage_of(&p, "s-smash-straight-net"), StageNow::Now);
        assert_eq!(stage_of(&p, "s-smash-cross"), StageNow::Next);
    }

    #[test]
    fn unlock_says_which_gap_holds_back_the_most() {
        // 啟動慢，其他都好：該先補的就是啟動，而且說得出能多用哪幾個
        let slow = m(&[("footwork.split_rate", 0.95), ("footwork.first_step_s", 0.55), ("kinetic.sequence_ok_rate", 0.95), ("racket.contact_forward_m", 0.3), ("landing.valgus_events", 0.0)]);
        let p = plan(Discipline::Ms, &slow);
        assert_eq!(p.unlock.len(), 1);
        assert_eq!(p.unlock[0].gate, "first");
        assert_eq!(p.unlock[0].value_zh, "0.55 秒");
        assert!(p.unlock[0].n >= 5);
        let c = p.items.iter().find(|a| a.id == "s-net-control").unwrap().checks.iter().find(|c| c.gate == "first").unwrap().clone();
        assert_eq!((c.state, c.need_zh.as_str()), (CheckState::Short, "0.38 秒以內"));
    }

    #[test]
    fn discipline_baselines_use_real_pro_numbers() {
        let base = crate::templates::baseline();
        for d in Discipline::ALL {
            let t = baseline(d);
            assert_eq!((t.id.as_str(), t.kind.as_str()), (baseline_id(d).as_str(), "baseline"));
            assert_eq!(t.metrics["footwork.split_rate"], base.metrics["footwork.split_rate"], "跟項目無關的沿用");
            for (k, b) in &t.metrics {
                assert!(b.lo <= b.mean && b.mean <= b.hi, "{} {k}", d.name_zh());
                assert!(metric_label(k).is_some(), "{k}");
            }
            assert!(!t.metrics["strokes.attack_ratio"].source_zh.as_deref().unwrap_or("").contains("暫定"), "{}", d.name_zh());
        }
        // 女雙多拍多挑：進攻比例比男雙低（論文表 5）
        assert!(baseline(Discipline::Wd).metrics["strokes.attack_ratio"].mean < baseline(Discipline::Md).metrics["strokes.attack_ratio"].mean);
    }
}
