//! 發現（§10.1–§10.2）與修正紀錄（§10.9）。

use crate::evidence::{assign_tier, Elements, Evidence, MisuseRisk, Tier, TierDecision, TierPolicy};
use crate::obs::Coverage;
use crate::time::TimeUs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 漸進分析的階段（§13.11）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Scan,
    Initial,
    Deep,
    Demo,
    LongTerm,
}

impl Stage {
    pub fn label_zh(self) -> &'static str {
        match self {
            Stage::Scan => "A 快速掃描",
            Stage::Initial => "B 初步",
            Stage::Deep => "C 深度",
            Stage::Demo => "D 示範",
            Stage::LongTerm => "E 長期",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    Weakness,
    BadHabit,
    Risk,
    Strength,
    Regression,
}

impl FindingKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            FindingKind::Weakness => "短板",
            FindingKind::BadHabit => "壞習慣",
            FindingKind::Risk => "風險",
            FindingKind::Strength => "優勢",
            FindingKind::Regression => "退步",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Advice {
    pub text_zh: String,
    pub risk: MisuseRisk,
    /// 安全類建議（風險旗標下一律可給）。
    #[serde(default)]
    pub safety: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricLine {
    pub label_zh: String,
    pub value_zh: String,
    #[serde(default)]
    pub band_zh: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipRef {
    pub t_us: TimeUs,
    #[serde(default)]
    pub note_zh: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// 穩定編號：同一件事每次分析都用同一個 id，才能追蹤修正。
    pub id: String,
    pub kind: FindingKind,
    pub title_zh: String,
    #[serde(default)]
    pub situation_zh: String,
    #[serde(default)]
    pub metrics: Vec<MetricLine>,
    #[serde(default)]
    pub coverage: Option<Coverage>,
    #[serde(default)]
    pub coverage_label_zh: Option<String>,
    #[serde(default)]
    pub causes_zh: Vec<String>,
    #[serde(default)]
    pub cue: Option<Advice>,
    #[serde(default)]
    pub practice: Option<Advice>,
    #[serde(default)]
    pub target_zh: Option<String>,
    #[serde(default)]
    pub clips: Vec<ClipRef>,
    pub evidence: Evidence,
    /// 由主程式依專案的門檻重新計算；外掛填的會被覆蓋。
    #[serde(default)]
    pub decision: Option<TierDecision>,
    pub stage: Stage,
    #[serde(default)]
    pub producer: String,
    /// 因果鏈位置：0 = 最上游。
    #[serde(default)]
    pub upstream_rank: u32,
}

impl Finding {
    /// 要素由欄位推得，外掛不能自己宣稱。
    pub fn elements(&self) -> Elements {
        Elements {
            situation: !self.situation_zh.trim().is_empty(),
            measurement: !self.metrics.is_empty() || self.coverage.is_some(),
            causality: !self.causes_zh.is_empty(),
            cue: self.cue.is_some(),
            practice: self.practice.is_some(),
            target: self.target_zh.is_some(),
            clips: self.clips.len() as u32,
        }
    }

    pub fn decide(&mut self, policy: &TierPolicy) {
        self.decision = Some(assign_tier(&self.evidence, &self.elements(), policy));
    }

    pub fn tier(&self) -> Option<Tier> {
        self.decision.as_ref().and_then(|d| d.tier)
    }

    /// 依等級分出「可以給」與「暫不給」的建議（§0.3 第 9 條）。
    pub fn advice_split(&self) -> (Vec<&Advice>, Vec<&Advice>) {
        let max = self.tier().map(|t| t.max_risk());
        let mut allowed = Vec::new();
        let mut withheld = Vec::new();
        for a in [&self.cue, &self.practice].into_iter().flatten() {
            let by_tier = matches!(max, Some(m) if a.risk <= m);
            let by_safety = self.evidence.is_risk && a.safety;
            if by_tier || by_safety {
                allowed.push(a);
            } else {
                withheld.push(a);
            }
        }
        (allowed, withheld)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RevisionKind {
    New,
    TierChanged { from: Option<Tier>, to: Option<Tier> },
    Updated,
    Withdrawn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    pub run: u32,
    pub kind: RevisionKind,
    pub note_zh: String,
}

fn tier_label(t: Option<Tier>) -> &'static str {
    t.map(Tier::label_zh).unwrap_or("不列")
}

/// 跨次分析的發現紀錄。被推翻的發現移到 `withdrawn`，歷史永遠保留。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FindingLog {
    pub run: u32,
    pub current: BTreeMap<String, Finding>,
    #[serde(default)]
    pub withdrawn: BTreeMap<String, Finding>,
    #[serde(default)]
    pub history: BTreeMap<String, Vec<Revision>>,
    /// 每條發現最後一次被確認（外掛這次有跑、而且再提出一次）是第幾次分析。
    /// 外掛這次被擋下、失敗或略過時，舊發現還在 `current`，但不算這次的結果（見 `stale`）。
    /// 例外：分析被使用者取消時，沒輪到的外掛不算「沒確認」，見 `carry_over`。
    #[serde(default)]
    pub verified: BTreeMap<String, u32>,
    /// 這次沒勾的功能留下來的發現（發現 → 第幾次分析）：照舊保留，但跟這次重新確認的分開，不給新的建議
    #[serde(default)]
    pub carried: BTreeMap<String, u32>,
}

impl FindingLog {
    /// 讀檔（沒有檔案＝空紀錄）並補齊舊版欄位；檔案在卻讀不懂（本檔與副本都壞）時回空紀錄。
    /// 會接著寫回去的地方要用 `try_load`，不然一個壞檔就把整份歷史洗掉。
    pub fn load(path: &std::path::Path) -> FindingLog {
        Self::try_load(path).unwrap_or_default()
    }

    /// 沒有檔案＝空紀錄；檔案在卻讀不懂＝錯誤（不默默當成空的）。
    pub fn try_load(path: &std::path::Path) -> Result<FindingLog, String> {
        if !path.exists() {
            return Ok(FindingLog::default());
        }
        let mut log: FindingLog = crate::plugin::read_json(path)?;
        log.normalize();
        Ok(log)
    }

    /// 舊版紀錄沒有 `verified`：當成都是上次確認的（讀檔後、`begin_run` 之前呼叫）。
    pub fn normalize(&mut self) {
        let run = self.run;
        for id in self.current.keys() {
            self.verified.entry(id.clone()).or_insert(run);
        }
    }

    pub fn begin_run(&mut self) -> u32 {
        self.run += 1;
        self.run
    }

    /// 這次分析有確認過。
    pub fn is_current(&self, id: &str) -> bool {
        self.verified.get(id) == Some(&self.run)
    }

    /// 最後確認是第幾次分析。
    pub fn verified_run(&self, id: &str) -> Option<u32> {
        self.verified.get(id).copied()
    }

    /// 寫入一條發現；沒有變化時回傳 `None`。
    pub fn upsert(&mut self, f: Finding) -> Option<RevisionKind> {
        let id = f.id.clone();
        let prev = self.current.get(&id).or_else(|| self.withdrawn.get(&id));
        let (kind, note) = match prev {
            None => (RevisionKind::New, "新增".to_string()),
            Some(old) => {
                let (a, b) = (old.tier(), f.tier());
                if a != b {
                    (RevisionKind::TierChanged { from: a, to: b }, format!("等級 {} → {}", tier_label(a), tier_label(b)))
                } else if old.metrics != f.metrics || old.coverage != f.coverage {
                    (RevisionKind::Updated, "數值更新".to_string())
                } else if serde_json::to_value(old).ok() != serde_json::to_value(&f).ok() {
                    // 數值沒變，但標題、情境、建議或片段變了，也要留紀錄（不然使用者看不出內容換過）
                    (RevisionKind::Updated, "說明、建議或片段更新".to_string())
                } else if self.withdrawn.contains_key(&id) {
                    (RevisionKind::New, "重新出現".to_string())
                } else {
                    self.verified.insert(id.clone(), self.run);
                    self.current.insert(id, f);
                    return None;
                }
            }
        };
        self.withdrawn.remove(&id);
        self.history.entry(id.clone()).or_default().push(Revision { run: self.run, kind: kind.clone(), note_zh: note });
        self.verified.insert(id.clone(), self.run);
        self.current.insert(id, f);
        Some(kind)
    }

    /// 這次有跑、卻沒有再提出的發現，視為被推翻（例如多了證據之後）。
    pub fn withdraw_not_reemitted(&mut self, producers_ran: &BTreeSet<String>, emitted: &BTreeSet<String>) -> Vec<String> {
        let gone: Vec<String> = self
            .current
            .iter()
            .filter(|(id, f)| producers_ran.contains(&f.producer) && !emitted.contains(*id))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &gone {
            if let Some(f) = self.current.remove(id) {
                self.history.entry(id.clone()).or_default().push(Revision {
                    run: self.run,
                    kind: RevisionKind::Withdrawn,
                    note_zh: "這次分析沒有再出現（可能是多了證據後推翻）".to_string(),
                });
                self.withdrawn.insert(id.clone(), f);
            }
        }
        gone
    }

    /// 取消分析時用：還沒輪到（或正在跑就被取消）的外掛來不及重新確認，
    /// 它們在「上一次分析」確認過的發現照舊算數，不能因為這次取消就整批掉進過期。
    /// 只延續上一次確認過的；早就過期的（以前就被擋下、失敗、略過）維持過期。回傳延續的條數。
    pub fn carry_over(&mut self, producers: &BTreeSet<String>) -> usize {
        let prev = self.run.saturating_sub(1);
        let mut n = 0;
        for (id, f) in &self.current {
            if producers.contains(&f.producer) && self.verified.get(id) == Some(&prev) {
                self.verified.insert(id.clone(), self.run);
                n += 1;
            }
        }
        n
    }

    /// 這次沒勾的功能：上次確認過的發現照舊保留（不算過期），但記成「這次沒選」，不進主清單。
    pub fn carry_unselected(&mut self, producers: &BTreeSet<String>) -> usize {
        let prev = self.run.saturating_sub(1);
        let ids: Vec<String> = self.current.iter().filter(|(id, f)| producers.contains(&f.producer) && self.verified.get(*id) == Some(&prev)).map(|(id, _)| id.clone()).collect();
        for id in &ids {
            self.verified.insert(id.clone(), self.run);
            self.carried.insert(id.clone(), self.run);
        }
        ids.len()
    }

    /// 這次沒選、沿用上次的發現
    pub fn carried_this_run(&self) -> Vec<&Finding> {
        let mut v: Vec<&Finding> = self.current.values().filter(|f| f.tier().is_some() && self.carried.get(&f.id) == Some(&self.run)).collect();
        v.sort_by_key(|f| (!f.evidence.is_risk, std::cmp::Reverse(f.tier()), f.upstream_rank, f.id.clone()));
        v
    }

    /// 報告順序：風險優先，再依等級高低，再依因果鏈上游優先。只列這次確認過的（這次沒選而沿用的另外列）。
    pub fn ranked(&self) -> Vec<&Finding> {
        let mut v: Vec<&Finding> =
            self.current.values().filter(|f| f.tier().is_some() && self.is_current(&f.id) && self.carried.get(&f.id) != Some(&self.run)).collect();
        v.sort_by_key(|f| (!f.evidence.is_risk, std::cmp::Reverse(f.tier()), f.upstream_rank, f.id.clone()));
        v
    }

    /// 過期的發現：以前提出過，這次負責的外掛沒有跑（被擋下、失敗、略過、沒安裝），所以沒有重新確認。
    /// 不排進主清單，另外列出並說明原因；不當成被推翻。
    pub fn stale(&self) -> Vec<&Finding> {
        let mut v: Vec<&Finding> = self.current.values().filter(|f| f.tier().is_some() && !self.is_current(&f.id)).collect();
        v.sort_by_key(|f| (!f.evidence.is_risk, std::cmp::Reverse(f.tier()), f.upstream_rank, f.id.clone()));
        v
    }

    pub fn revisions_this_run(&self) -> Vec<(&String, &Revision)> {
        self.history.iter().flat_map(|(id, revs)| revs.iter().filter(|r| r.run == self.run).map(move |r| (id, r))).collect()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn broken_log_is_an_error_not_an_empty_history() {
        let d = std::env::temp_dir().join(format!("bm-findlog-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("findings.json");
        assert!(FindingLog::try_load(&p).unwrap().current.is_empty(), "沒有檔案＝空紀錄");
        std::fs::write(&p, b"{\"run\": 3, \"curr").unwrap();
        assert!(FindingLog::try_load(&p).is_err(), "壞檔要報錯，接著寫回去的人才不會洗掉歷史");
        crate::plugin::write_json_safe(&p, &FindingLog::default()).unwrap();
        std::fs::write(&p, b"{").unwrap();
        assert!(FindingLog::try_load(&p).is_ok(), "本檔寫到一半時讀副本");
    }

    use super::*;
    use crate::evidence::Claim;

    fn sample(k_bad: u32) -> Finding {
        let mut f = Finding {
            id: "footwork:split_step_rate".into(),
            kind: FindingKind::BadHabit,
            title_zh: "對手出手時常沒有分腿墊步".into(),
            situation_zh: "對手擊球、你準備接球".into(),
            metrics: vec![],
            coverage: Some(Coverage { yes: 12 - k_bad, no: k_bad, unseen: 0 }),
            coverage_label_zh: Some("墊步".into()),
            causes_zh: vec!["上游環節".into()],
            cue: Some(Advice { text_zh: "提示".into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice { text_zh: "改握拍".into(), risk: MisuseRisk::High, safety: false }),
            target_zh: Some("≥80%".into()),
            clips: (0..3).map(|i| ClipRef { t_us: i, note_zh: None }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad, n_seen: 12, p0: 0.2 }, n_unseen: 0, is_risk: false },
            decision: None,
            stage: Stage::Initial,
            producer: "footwork".into(),
            upstream_rank: 0,
        };
        f.decide(&TierPolicy::default());
        f
    }

    #[test]
    fn advice_gated_by_tier() {
        let mut f = sample(6);
        assert_eq!(f.tier(), Some(Tier::Confirmed));
        assert_eq!(f.advice_split().1.len(), 0);
        f.evidence.claim = Claim::RateAbove { k_bad: 3, n_seen: 5, p0: 0.2 };
        f.decide(&TierPolicy::default());
        assert_eq!(f.tier(), Some(Tier::Suspected));
        let (ok, held) = f.advice_split();
        assert_eq!(ok.len(), 1);
        assert_eq!(held[0].text_zh, "改握拍");
    }

    #[test]
    fn revisions_are_tracked() {
        let mut log = FindingLog::default();
        log.begin_run();
        assert_eq!(log.upsert(sample(6)), Some(RevisionKind::New));
        log.begin_run();
        assert_eq!(log.upsert(sample(6)), None);
        let mut weaker = sample(3);
        weaker.evidence.claim = Claim::RateAbove { k_bad: 3, n_seen: 5, p0: 0.2 };
        weaker.decide(&TierPolicy::default());
        assert!(matches!(log.upsert(weaker), Some(RevisionKind::TierChanged { .. })));
        log.begin_run();
        let ran: BTreeSet<String> = ["footwork".to_string()].into();
        let gone = log.withdraw_not_reemitted(&ran, &BTreeSet::new());
        assert_eq!(gone.len(), 1);
        assert!(log.current.is_empty());
        assert_eq!(log.history["footwork:split_step_rate"].len(), 3);
    }

    #[test]
    fn findings_go_stale_when_producer_does_not_run() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        assert_eq!(log.ranked().len(), 1);
        // 第二次：步法外掛被擋下（例如骨架不夠）→ 沒有跑、也沒有推翻
        log.begin_run();
        let ran: BTreeSet<String> = BTreeSet::new();
        log.withdraw_not_reemitted(&ran, &BTreeSet::new());
        assert!(log.ranked().is_empty(), "沒重新確認的不能排進主清單");
        assert_eq!(log.stale().len(), 1);
        assert_eq!(log.verified_run("footwork:split_step_rate"), Some(1));
        // 第三次又跑了 → 回到主清單
        log.begin_run();
        log.upsert(sample(6));
        assert_eq!(log.ranked().len(), 1);
        assert!(log.stale().is_empty());
    }

    /// 這次沒勾的功能：上次的發現保留，但另外列，不算這次重新確認（不進主清單、不給新的建議）
    #[test]
    fn unselected_findings_are_kept_but_listed_apart() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        log.begin_run();
        let unselected: BTreeSet<String> = ["footwork".to_string()].into();
        assert_eq!(log.carry_unselected(&unselected), 1);
        assert!(log.ranked().is_empty(), "沒選的不能混進這次確認的主清單");
        assert!(log.stale().is_empty(), "沒選不是過期");
        assert_eq!(log.carried_this_run().len(), 1);
        // 下一次勾回來、重新確認 → 回到主清單
        log.begin_run();
        log.upsert(sample(6));
        assert_eq!(log.ranked().len(), 1);
        assert!(log.carried_this_run().is_empty());
    }

    #[test]
    fn cancelled_run_keeps_findings_of_producers_that_never_ran() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        assert_eq!(log.ranked().len(), 1);
        // 第二次分析在步法外掛輪到之前就被取消：上次確認過的發現不能憑空變成「過期」
        log.begin_run();
        assert!(log.ranked().is_empty(), "還沒延續之前，這次確實沒有確認");
        let carry: BTreeSet<String> = ["footwork".to_string()].into();
        assert_eq!(log.carry_over(&carry), 1);
        assert_eq!(log.ranked().len(), 1, "取消之後，報告仍然有上次的發現");
        assert!(log.stale().is_empty());
        assert_eq!(log.verified_run("footwork:split_step_rate"), Some(2));
        // 延續不算新的變動：沒有多出一筆歷史、也沒有被推翻
        assert_eq!(log.history["footwork:split_step_rate"].len(), 1);
        assert!(log.withdrawn.is_empty());
    }

    #[test]
    fn carry_over_does_not_revive_findings_that_were_already_stale() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        // 第二次：步法外掛被擋下（沒跑、沒推翻）→ 過期
        log.begin_run();
        log.withdraw_not_reemitted(&BTreeSet::new(), &BTreeSet::new());
        assert_eq!(log.stale().len(), 1);
        // 第三次被取消：早就過期的不能因為「延續」被當成這次確認過
        log.begin_run();
        let carry: BTreeSet<String> = ["footwork".to_string()].into();
        assert_eq!(log.carry_over(&carry), 0);
        assert!(log.ranked().is_empty());
        assert_eq!(log.stale().len(), 1);
        assert_eq!(log.verified_run("footwork:split_step_rate"), Some(1));
    }

    #[test]
    fn carry_over_only_touches_named_producers() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        let mut other = sample(6);
        other.id = "serve:something".into();
        other.producer = "serve".into();
        log.upsert(other);
        log.begin_run();
        // 只有步法外掛沒輪到；發球外掛已經在這次重新確認過
        let mut re = sample(6);
        re.id = "serve:something".into();
        re.producer = "serve".into();
        log.upsert(re);
        let carry: BTreeSet<String> = ["footwork".to_string()].into();
        assert_eq!(log.carry_over(&carry), 1);
        assert_eq!(log.ranked().len(), 2);
        // 沒點名的外掛維持原樣：這次沒確認的話不會被延續
        let mut log2 = FindingLog::default();
        log2.begin_run();
        log2.upsert(sample(6));
        log2.begin_run();
        assert_eq!(log2.carry_over(&BTreeSet::new()), 0);
        assert!(log2.ranked().is_empty());
    }

    #[test]
    fn text_only_change_is_recorded() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        log.begin_run();
        let mut f = sample(6);
        f.title_zh = "換了說法".into();
        assert_eq!(log.upsert(f), Some(RevisionKind::Updated), "只有文字變也要記一筆");
        log.begin_run();
        let mut f = sample(6);
        f.title_zh = "換了說法".into();
        assert_eq!(log.upsert(f), None, "完全一樣就不記");
    }

    #[test]
    fn old_logs_without_verified_are_treated_as_last_run() {
        let mut log = FindingLog::default();
        log.begin_run();
        log.upsert(sample(6));
        log.verified.clear();
        log.normalize();
        assert_eq!(log.ranked().len(), 1);
    }
}
