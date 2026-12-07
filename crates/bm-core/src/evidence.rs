//! 證據等級（規格 §10.5）與建議錯用風險。
//!
//! 等級由主程式統一計算，外掛只提供證據；要素（情境、量測、因果…）由發現本身的欄位推得，
//! 外掛不能自己宣稱「要素齊全」。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Observation,
    Suspected,
    Confirmed,
}

impl Tier {
    pub fn label_zh(self) -> &'static str {
        match self {
            Tier::Observation => "觀察級",
            Tier::Suspected => "疑似級",
            Tier::Confirmed => "確認級",
        }
    }

    /// 這個等級允許的最高錯用風險（§0.3 第 9 條）。
    pub fn max_risk(self) -> MisuseRisk {
        match self {
            Tier::Observation => MisuseRisk::Low,
            Tier::Suspected => MisuseRisk::Medium,
            Tier::Confirmed => MisuseRisk::High,
        }
    }
}

/// 判斷錯了照做，會不會退步或受傷。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MisuseRisk {
    Low,
    Medium,
    High,
}

impl MisuseRisk {
    pub fn label_zh(self) -> &'static str {
        match self {
            MisuseRisk::Low => "低",
            MisuseRisk::Medium => "中",
            MisuseRisk::High => "高",
        }
    }
}

/// 比例的 Wilson 信賴區間；`n == 0` 時回傳 (0, 1)。
pub fn wilson(k: u32, n: u32, z: f64) -> (f64, f64) {
    if n == 0 {
        return (0.0, 1.0);
    }
    let n_f = n as f64;
    let p = k as f64 / n_f;
    let z2 = z * z;
    let denom = 1.0 + z2 / n_f;
    let center = (p + z2 / (2.0 * n_f)) / denom;
    let half = z * (p * (1.0 - p) / n_f + z2 / (4.0 * n_f * n_f)).sqrt() / denom;
    ((center - half).max(0.0), (center + half).min(1.0))
}

/// 等級門檻（預設值，可依 M0b 的資料校準）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierPolicy {
    pub z: f64,
    pub suspected_min_k: u32,
    pub suspected_min_frac: f64,
    pub confirmed_min_n: u32,
    pub confirmed_min_effect: f64,
    pub observation_min_effect: f64,
    pub max_unseen_frac: f64,
}

impl Default for TierPolicy {
    fn default() -> Self {
        TierPolicy {
            z: 1.96,
            suspected_min_k: 3,
            suspected_min_frac: 2.0 / 3.0,
            confirmed_min_n: 8,
            confirmed_min_effect: 2.0,
            observation_min_effect: 1.0,
            max_unseen_frac: 0.4,
        }
    }
}

/// 發現主張的是哪一種事。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Claim {
    /// 「不好的事太常發生」：看得到的 `n_seen` 次裡有 `k_bad` 次，真實比例高於 `p0`。
    RateAbove { k_bad: u32, n_seen: u32, p0: f64 },
    /// 「每次都偏同一邊」：`k_consistent` 次方向一致，偏差／誤差比為 `effect_ratio`。
    Consistent { k_consistent: u32, n_seen: u32, effect_ratio: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub claim: Claim,
    #[serde(default)]
    pub n_unseen: u32,
    /// 風險旗標：一次就報，不受等級限制（建議只限安全類）。
    #[serde(default)]
    pub is_risk: bool,
}

/// 七要素（§10.2）的有無。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elements {
    pub situation: bool,
    pub measurement: bool,
    pub causality: bool,
    pub cue: bool,
    pub practice: bool,
    pub target: bool,
    pub clips: u32,
}

impl Elements {
    pub fn missing_for_confirmed(&self) -> Vec<&'static str> {
        let mut m = Vec::new();
        if !self.situation {
            m.push("情境");
        }
        if !self.measurement {
            m.push("量測");
        }
        if !self.causality {
            m.push("因果");
        }
        if !self.cue {
            m.push("提示語");
        }
        if !self.practice {
            m.push("練習");
        }
        if !self.target {
            m.push("達標線");
        }
        if self.clips < 3 {
            m.push("證據片段 3 段");
        }
        m
    }

    pub fn missing_for_suspected(&self) -> Vec<&'static str> {
        let mut m = Vec::new();
        if !self.situation {
            m.push("情境");
        }
        if !self.measurement {
            m.push("量測");
        }
        if !self.causality {
            m.push("可能原因");
        }
        if self.clips < 3 {
            m.push("證據片段 3 段");
        }
        m
    }

    pub fn missing_for_observation(&self) -> Vec<&'static str> {
        let mut m = Vec::new();
        if !self.situation {
            m.push("情境");
        }
        if !self.measurement {
            m.push("量測");
        }
        if self.clips < 1 {
            m.push("證據片段");
        }
        m
    }
}

/// 等級判定結果；`notes_zh` 說明為什麼沒有更高（透明，不黑箱）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TierDecision {
    pub tier: Option<Tier>,
    #[serde(default)]
    pub notes_zh: Vec<String>,
}

pub fn assign_tier(ev: &Evidence, el: &Elements, p: &TierPolicy) -> TierDecision {
    let mut notes = Vec::new();
    let (k, n) = match ev.claim {
        Claim::RateAbove { k_bad, n_seen, .. } => (k_bad, n_seen),
        Claim::Consistent { k_consistent, n_seen, .. } => (k_consistent, n_seen),
    };

    let mut tier: Option<Tier> = match ev.claim {
        Claim::RateAbove { k_bad, n_seen, p0 } => {
            if k_bad == 0 {
                notes.push("沒有看到不好的例子".to_string());
                None
            } else {
                let frac = k_bad as f64 / n_seen.max(1) as f64;
                let (lo, _) = wilson(k_bad, n_seen, p.z);
                if n_seen >= p.confirmed_min_n && lo > p0 {
                    Some(Tier::Confirmed)
                } else {
                    if n_seen < p.confirmed_min_n {
                        notes.push(format!("確認級需要至少 {} 次看得到（目前 {}）", p.confirmed_min_n, n_seen));
                    } else {
                        notes.push(format!("比例的信賴下界 {:.0}% 沒有超過門檻 {:.0}%", lo * 100.0, p0 * 100.0));
                    }
                    if k_bad >= p.suspected_min_k && frac > p0 {
                        Some(Tier::Suspected)
                    } else {
                        if k_bad < p.suspected_min_k {
                            notes.push(format!("疑似級需要至少 {} 次（目前 {}）", p.suspected_min_k, k_bad));
                        }
                        Some(Tier::Observation)
                    }
                }
            }
        }
        Claim::Consistent { k_consistent, n_seen, effect_ratio } => {
            if k_consistent == 0 || effect_ratio < p.observation_min_effect {
                notes.push("差異沒有大於量測誤差".to_string());
                None
            } else {
                let frac = k_consistent as f64 / n_seen.max(1) as f64;
                let (lo, _) = wilson(k_consistent, n_seen, p.z);
                if n_seen >= p.confirmed_min_n && lo >= 0.5 && effect_ratio >= p.confirmed_min_effect {
                    Some(Tier::Confirmed)
                } else {
                    if n_seen < p.confirmed_min_n {
                        notes.push(format!("確認級需要至少 {} 次看得到（目前 {}）", p.confirmed_min_n, n_seen));
                    }
                    if effect_ratio < p.confirmed_min_effect {
                        notes.push(format!("差異是誤差的 {:.1} 倍，確認級要 {:.1} 倍", effect_ratio, p.confirmed_min_effect));
                    }
                    if k_consistent >= p.suspected_min_k && frac >= p.suspected_min_frac {
                        Some(Tier::Suspected)
                    } else {
                        notes.push(format!(
                            "疑似級需要至少 {} 次、{:.0}% 方向一致（目前 {} 次、{:.0}%）",
                            p.suspected_min_k,
                            p.suspected_min_frac * 100.0,
                            k_consistent,
                            frac * 100.0
                        ));
                        Some(Tier::Observation)
                    }
                }
            }
        }
    };

    if ev.is_risk && tier.is_none() && k >= 1 {
        tier = Some(Tier::Observation);
        notes.push("風險旗標：出現一次就報".to_string());
    }

    let total = n + ev.n_unseen;
    if total > 0 {
        let uf = ev.n_unseen as f64 / total as f64;
        if uf > p.max_unseen_frac && tier > Some(Tier::Observation) {
            tier = Some(Tier::Observation);
            notes.push(format!(
                "看不到的比例 {:.0}% 超過 {:.0}%，最高只到觀察級",
                uf * 100.0,
                p.max_unseen_frac * 100.0
            ));
        }
    }

    if tier == Some(Tier::Confirmed) {
        let miss = el.missing_for_confirmed();
        if !miss.is_empty() {
            tier = Some(Tier::Suspected);
            notes.push(format!("確認級缺要素：{}", miss.join("、")));
        }
    }
    if tier == Some(Tier::Suspected) {
        let miss = el.missing_for_suspected();
        if !miss.is_empty() {
            tier = Some(Tier::Observation);
            notes.push(format!("疑似級缺要素：{}", miss.join("、")));
        }
    }
    if tier == Some(Tier::Observation) {
        let miss = el.missing_for_observation();
        if !miss.is_empty() {
            tier = None;
            notes.push(format!("連觀察級都缺要素：{}", miss.join("、")));
        }
    }

    TierDecision { tier, notes_zh: notes }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Elements {
        Elements { situation: true, measurement: true, causality: true, cue: true, practice: true, target: true, clips: 3 }
    }

    #[test]
    fn wilson_known_value() {
        let (lo, hi) = wilson(6, 12, 1.96);
        assert!((lo - 0.2538).abs() < 0.002, "lo={lo}");
        assert!((hi - 0.7462).abs() < 0.002, "hi={hi}");
    }

    #[test]
    fn rate_claim_confirmed_when_lower_bound_exceeds_p0() {
        let ev = Evidence { claim: Claim::RateAbove { k_bad: 6, n_seen: 12, p0: 0.2 }, n_unseen: 4, is_risk: false };
        let d = assign_tier(&ev, &full(), &TierPolicy::default());
        assert_eq!(d.tier, Some(Tier::Confirmed));
    }

    #[test]
    fn missing_elements_downgrade() {
        let ev = Evidence { claim: Claim::RateAbove { k_bad: 6, n_seen: 12, p0: 0.2 }, n_unseen: 0, is_risk: false };
        let mut el = full();
        el.practice = false;
        let d = assign_tier(&ev, &el, &TierPolicy::default());
        assert_eq!(d.tier, Some(Tier::Suspected));
        assert!(d.notes_zh.iter().any(|n| n.contains("練習")));
    }

    #[test]
    fn too_many_unseen_caps_at_observation() {
        let ev = Evidence { claim: Claim::RateAbove { k_bad: 6, n_seen: 12, p0: 0.2 }, n_unseen: 10, is_risk: false };
        let d = assign_tier(&ev, &full(), &TierPolicy::default());
        assert_eq!(d.tier, Some(Tier::Observation));
    }

    #[test]
    fn single_event_is_observation() {
        let ev = Evidence { claim: Claim::Consistent { k_consistent: 1, n_seen: 1, effect_ratio: 3.0 }, n_unseen: 0, is_risk: false };
        let el = Elements { situation: true, measurement: true, clips: 1, ..Default::default() };
        assert_eq!(assign_tier(&ev, &el, &TierPolicy::default()).tier, Some(Tier::Observation));
    }

    #[test]
    fn risk_reported_once() {
        let ev = Evidence { claim: Claim::Consistent { k_consistent: 1, n_seen: 4, effect_ratio: 0.5 }, n_unseen: 0, is_risk: true };
        let el = Elements { situation: true, measurement: true, clips: 1, ..Default::default() };
        assert_eq!(assign_tier(&ev, &el, &TierPolicy::default()).tier, Some(Tier::Observation));
    }

    #[test]
    fn small_effect_is_not_reported() {
        let ev = Evidence { claim: Claim::Consistent { k_consistent: 9, n_seen: 10, effect_ratio: 0.6 }, n_unseen: 0, is_risk: false };
        assert_eq!(assign_tier(&ev, &full(), &TierPolicy::default()).tier, None);
    }
}
