//! 中文報告。

use crate::finding::{Finding, Revision, RevisionKind};
use crate::time::clock;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleStatus {
    Ran,
    Failed,
    Blocked,
    Planned,
    Skipped,
}

impl ModuleStatus {
    pub fn label_zh(self) -> &'static str {
        match self {
            ModuleStatus::Ran => "完成",
            ModuleStatus::Failed => "失敗",
            ModuleStatus::Blocked => "條件不足",
            ModuleStatus::Planned => "尚未實作",
            ModuleStatus::Skipped => "略過",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModuleRecord {
    pub id: String,
    pub title_zh: String,
    pub status: ModuleStatus,
    #[serde(default)]
    pub detail_zh: String,
    #[serde(default)]
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnlockItem {
    pub kind: String,
    pub hint_zh: String,
    /// 補上這項就能跑的外掛
    pub unlocks: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSummary {
    pub run: u32,
    pub modules: Vec<ModuleRecord>,
    /// 已實作、補資料就能跑的
    pub unlock: Vec<UnlockItem>,
    /// 規格內、尚未實作的外掛（條件已滿足的會特別標出）
    pub planned: Vec<ModuleRecord>,
    #[serde(default)]
    pub total_ms: u64,
    /// 開始時間（Unix 秒）
    #[serde(default)]
    pub started_unix: u64,
    /// 各外掛回報的關鍵數字（長期追蹤用）
    #[serde(default)]
    pub metrics: std::collections::BTreeMap<String, f64>,
}

/// 過期發現的原因：負責的外掛這次為什麼沒有跑。
pub fn stale_reason_zh(f: &Finding, verified_run: Option<u32>, summary: &RunSummary) -> String {
    let when = verified_run.map(|r| format!("（第 {r} 次分析的結果）")).unwrap_or_default();
    let why = match summary.modules.iter().find(|m| m.id == f.producer) {
        Some(m) => match m.status {
            ModuleStatus::Blocked => format!("這次「{}」條件不足沒有跑：{}", m.title_zh, m.detail_zh),
            ModuleStatus::Failed => format!("這次「{}」失敗：{}", m.title_zh, m.detail_zh),
            ModuleStatus::Skipped => format!("這次「{}」略過：{}", m.title_zh, m.detail_zh),
            _ => format!("這次「{}」缺少需要的資料，沒辦法重新確認", m.title_zh),
        },
        None => format!("這次沒有「{}」這個功能（沒安裝或已移除）", f.producer),
    };
    format!("{why}{when}")
}

pub fn render_finding(i: usize, f: &Finding) -> String {
    let mut s = String::new();
    let tier = f.tier().map(|t| t.label_zh()).unwrap_or("不列");
    s.push_str(&format!("【發現 {}】{}　　{}（{}）\n", i, f.title_zh, tier, f.kind.label_zh()));
    if !f.situation_zh.is_empty() {
        s.push_str(&format!("情境　{}\n", f.situation_zh));
    }
    let mut first = true;
    if let Some(c) = &f.coverage {
        let label = f.coverage_label_zh.as_deref().unwrap_or("出現");
        s.push_str(&format!("量測　{}\n", c.describe_zh(label)));
        first = false;
    }
    for m in &f.metrics {
        let head = if first { "量測　" } else { "　　　" };
        first = false;
        match &m.band_zh {
            Some(b) => s.push_str(&format!("{head}{}：{}（{}）\n", m.label_zh, m.value_zh, b)),
            None => s.push_str(&format!("{head}{}：{}\n", m.label_zh, m.value_zh)),
        }
    }
    for (k, c) in f.causes_zh.iter().enumerate() {
        s.push_str(&format!("{}{}\n", if k == 0 { "因果　" } else { "　　　" }, c));
    }
    let (allowed, withheld) = f.advice_split();
    for a in &allowed {
        let head = if Some(*a) == f.cue.as_ref() { "提示　" } else { "練習　" };
        s.push_str(&format!("{head}{}（錯用風險：{}）\n", a.text_zh, a.risk.label_zh()));
    }
    if let Some(t) = &f.target_zh {
        s.push_str(&format!("達標　{}\n", t));
    }
    if !f.clips.is_empty() {
        let list: Vec<String> = f
            .clips
            .iter()
            .take(6)
            .map(|c| match &c.note_zh {
                Some(n) => format!("{}（{}）", clock(c.t_us), n),
                None => clock(c.t_us),
            })
            .collect();
        s.push_str(&format!("片段　{}\n", list.join("、")));
    }
    for a in &withheld {
        s.push_str(&format!(
            "暫不給　{}（錯用風險{}，目前只到{}）\n",
            a.text_zh,
            a.risk.label_zh(),
            tier
        ));
    }
    if let Some(d) = &f.decision {
        if !d.notes_zh.is_empty() {
            s.push_str(&format!("等級說明　{}\n", d.notes_zh.join("；")));
        }
    }
    s
}

/// 這次失敗的功能（不是「條件不足」）：放在報告最前面，原因要直接看得到。
pub fn failure_lines_zh(summary: &RunSummary) -> Vec<String> {
    summary
        .modules
        .iter()
        .filter(|m| m.status == ModuleStatus::Failed)
        .map(|m| format!("⚠ 「{}」失敗：{}", m.title_zh, if m.detail_zh.is_empty() { "沒有說明原因" } else { &m.detail_zh }))
        .collect()
}

/// `stale`：過期的發現與原因（見 `stale_reason_zh`），列在主清單之後，不編號、不給建議。
pub fn render_zh(findings: &[&Finding], stale: &[(&Finding, String)], revisions: &[(&String, &Revision)], summary: &RunSummary) -> String {
    let mut s = String::new();
    s.push_str(&format!("羽球 AI 教練｜分析報告（第 {} 次執行）\n", summary.run));
    s.push_str("════════════════════════════════════════\n");
    for line in failure_lines_zh(summary) {
        s.push_str(&line);
        s.push('\n');
    }
    if findings.is_empty() {
        s.push_str("這次沒有可報告的發現。下面的解鎖清單說明還缺什麼資料。\n");
    }
    for (i, f) in findings.iter().enumerate() {
        s.push('\n');
        s.push_str(&render_finding(i + 1, f));
    }
    if !stale.is_empty() {
        s.push_str("\n── 過期：以前的結果，這次沒有重新確認（不列入建議） ──\n");
        for (f, why) in stale {
            s.push_str(&format!("・{}\n　{}\n", f.title_zh, why));
        }
    }

    let changed: Vec<_> = revisions.iter().filter(|(_, r)| r.kind != RevisionKind::New).collect();
    if !changed.is_empty() {
        s.push_str("\n── 這次的修正 ──\n");
        for (id, r) in changed {
            s.push_str(&format!("・{}：{}\n", id, r.note_zh));
        }
    }

    if !summary.unlock.is_empty() {
        s.push_str("\n── 解鎖清單：補上這些，能多看到 ──\n");
        for u in &summary.unlock {
            s.push_str(&format!("・{}\n　→ {}\n", u.hint_zh, u.unlocks.join("、")));
        }
    }
    if !summary.planned.is_empty() {
        s.push_str("\n── 規格內、尚未實作的外掛 ──\n");
        for m in &summary.planned {
            s.push_str(&format!("・{}：{}\n", m.title_zh, m.detail_zh));
        }
    }
    s.push_str("\n── 外掛執行狀態 ──\n");
    for m in &summary.modules {
        let t = if m.status == ModuleStatus::Ran { format!("（{} ms）", m.elapsed_ms) } else { String::new() };
        s.push_str(&format!("・{}　{}{}　{}\n", m.title_zh, m.status.label_zh(), t, m.detail_zh));
    }
    s.push_str(&format!("\n總耗時 {} ms\n", summary.total_ms));
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_module_reason_is_on_top_of_the_report() {
        let summary = RunSummary {
            run: 1,
            modules: vec![
                ModuleRecord { id: "import".into(), title_zh: "匯入感知資料".into(), status: ModuleStatus::Failed, detail_zh: "第 6173 行格式錯誤：missing field `map`".into(), elapsed_ms: 3 },
                ModuleRecord { id: "kinetic-chain".into(), title_zh: "發力鏈".into(), status: ModuleStatus::Blocked, detail_zh: "需要 3D 骨架".into(), elapsed_ms: 0 },
            ],
            ..Default::default()
        };
        let text = render_zh(&[], &[], &[], &summary);
        let body: Vec<&str> = text.lines().skip(2).collect();
        assert!(body[0].contains("「匯入感知資料」失敗") && body[0].contains("missing field"), "失敗原因要在第一行：{text}");
        assert!(!body[0].contains("發力鏈"), "條件不足不是失敗");
        assert_eq!(failure_lines_zh(&summary).len(), 1);
    }
}
