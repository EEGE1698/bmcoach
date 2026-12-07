//! 外掛：上手揮拍的發力鏈時序（需要 3D 骨架；建議 100 fps 以上，幀率較低時照算，分不出先後的不下結論）。
//!
//! 每次正手上手擊球（殺、高遠、切），在擊球前 0.35 秒到擊球後 0.05 秒內找各環節速度峰值的時間：
//! 骨盆轉動 → 軀幹轉動 → 上臂 → 手肘伸直 → 手腕。理想是由近到遠依序；
//! 最常見的問題是「手臂先發力」：上臂或手肘的峰值比軀幹早。

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::{HitsFile, IdentityFile, StrokeTypesFile};
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::math::V3;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::pose3d::{Pose3Store, Track3};
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;
use bm_kin::kin3d::{angle_at, angular_speed, deriv, peak, smooth, speed, sub, unwrap, yaw};

const TOL_MS: f64 = 10.0;

fn main() {
    plugin_main(run)
}

struct Seq {
    t_hit: i64,
    /// 骨盆、軀幹、上臂、手肘、手腕的峰值時間（相對擊球，毫秒）
    ms: [f64; 5],
}

const NAMES: [&str; 5] = ["骨盆", "軀幹", "上臂", "手肘", "手腕"];

fn series(tr: &Track3, n: usize, f: impl Fn(&Track3, usize) -> Option<f64>) -> Vec<Option<f64>> {
    (0..n).map(|i| f(tr, i)).collect()
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let store = Pose3Store::read_from(&job.require_path(kinds::POSE3D)?).map_err(|e| format!("讀 3D 骨架失敗：{e}"))?;
    let ident: IdentityFile = read_json(&job.require_path(kinds::IDENTITY)?)?;
    let me = ident.me;
    let right = ident.handedness != bm_core::court::Handedness::Left;
    let tr = store.track(me).ok_or(format!("3D 骨架裡沒有編號 {me}"))?;
    let t = &store.times_us;
    let n = t.len();
    let frame_ms = if store.fps > 0.0 { 1000.0 / store.fps } else { 1000.0 / 30.0 };
    // 平滑視窗固定在約 ±8 ms（以前固定 5 幀：240 fps 是 ±8 ms，30 fps 會變成 ±67 ms，把峰值抹平）
    let k = (store.fps * 0.008).round().max(0.0) as usize;
    // 我的上手正手擊球：有球種就用球種；沒有就用「擊球時手腕高於頭」判斷
    let strokes: Option<StrokeTypesFile> = job.input_path(kinds::STROKE_TYPES).map(|p| read_json(&p)).transpose()?;
    let hits: HitsFile = read_json(&job.require_path(kinds::HITS)?)?;
    let (wr, sh, el, hp_r, hp_l, sh_l) = if right {
        (Joint::RightWrist, Joint::RightShoulder, Joint::RightElbow, Joint::RightHip, Joint::LeftHip, Joint::LeftShoulder)
    } else {
        (Joint::LeftWrist, Joint::LeftShoulder, Joint::LeftElbow, Joint::LeftHip, Joint::RightHip, Joint::RightShoulder)
    };
    let my_overheads: Vec<i64> = match &strokes {
        Some(s) => s
            .strokes
            .iter()
            .filter(|x| x.hitter == Some(me) && x.overhead == Some(true) && x.hand.as_deref() != Some("backhand") && x.stroke != "unknown")
            .map(|x| x.t_us)
            .collect(),
        None => hits
            .hits
            .iter()
            .filter(|h| h.hitter == Some(me))
            .filter(|h| {
                let f = store.frame_at(h.t_us);
                match (tr.joint(f, wr).seen(), tr.joint(f, Joint::Nose).seen()) {
                    (Some(w), Some(no)) => w[2] > no[2],
                    _ => false,
                }
            })
            .map(|h| h.t_us)
            .collect(),
    };
    // 各環節的速度序列
    let mut pel = series(tr, n, |tr, f| Some(yaw(tr.joint(f, hp_l).seen().copied()?, tr.joint(f, hp_r).seen().copied()?)));
    let mut tru = series(tr, n, |tr, f| Some(yaw(tr.joint(f, sh_l).seen().copied()?, tr.joint(f, sh).seen().copied()?)));
    unwrap(&mut pel);
    unwrap(&mut tru);
    let pel_v = smooth(&deriv(&pel, t), k);
    let tru_v = smooth(&deriv(&tru, t), k);
    let arm: Vec<Option<V3>> = (0..n).map(|f| Some(sub(tr.joint(f, el).seen().copied()?, tr.joint(f, sh).seen().copied()?))).collect();
    let arm_v = smooth(&angular_speed(&arm, t), k);
    let elbow_ang = series(tr, n, |tr, f| angle_at(tr.joint(f, sh).seen().copied()?, tr.joint(f, el).seen().copied()?, tr.joint(f, wr).seen().copied()?));
    let elbow_v = smooth(&deriv(&elbow_ang, t), k);
    let wrist_p: Vec<Option<V3>> = (0..n).map(|f| tr.joint(f, wr).seen().copied()).collect();
    let wrist_v = smooth(&speed(&wrist_p, t), k);

    let mut seqs = Vec::new();
    for &th in &my_overheads {
        let r = store.frames_between(th - 350_000, th + 50_000);
        let pk = |s: &Vec<Option<f64>>| peak(s, t, r.clone()).map(|p| (p.0 - th) as f64 / 1000.0);
        if let (Some(a), Some(b), Some(c), Some(d), Some(e)) = (pk(&pel_v), pk(&tru_v), pk(&arm_v), pk(&elbow_v), pk(&wrist_v)) {
            seqs.push(Seq { t_hit: th, ms: [a, b, c, d, e] });
        }
    }
    let n_s = seqs.len() as u32;
    let mut bad: Vec<&Seq> = Vec::new();
    let mut good: Vec<&Seq> = Vec::new();
    let mut unclear = 0u32;
    for s in &seqs {
        match classify(&s.ms, frame_ms) {
            Order::ArmFirst => bad.push(s),
            Order::Ok => good.push(s),
            Order::PelvisLate => {}
            Order::Unclear => unclear += 1,
        }
    }
    let mean = |v: &[&Seq], i: usize| if v.is_empty() { f64::NAN } else { v.iter().map(|s| s.ms[i]).sum::<f64>() / v.len() as f64 };
    let fmt_seq = |v: &[&Seq]| (0..5).map(|i| format!("{} {:+.0}", NAMES[i], mean(v, i))).collect::<Vec<_>>().join("、");
    // 分得出先後的揮拍：比例的分母、證據的樣本數都只算這些（分不出來的不算對也不算錯）
    let seen = n_s - unclear;
    let mut findings = Vec::new();
    if !bad.is_empty() {
        let lag = bad.iter().map(|s| s.ms[1] - s.ms[2].min(s.ms[3])).sum::<f64>() / bad.len() as f64;
        let mut metrics = vec![
            MetricLine {
                label_zh: "手臂先發力".into(),
                value_zh: if unclear > 0 {
                    format!("{}/{seen} 次分得出先後的上手擊球（另 {unclear} 次分不出）", bad.len())
                } else {
                    format!("{}/{n_s} 次上手擊球", bad.len())
                },
                band_zh: None,
            },
            MetricLine { label_zh: "這幾拍的峰值時間（毫秒，相對擊球）".into(), value_zh: fmt_seq(&bad), band_zh: Some("理想：骨盆 → 軀幹 → 上臂 → 手肘 → 手腕".into()) },
        ];
        if !good.is_empty() {
            metrics.push(MetricLine { label_zh: "你順序對的幾拍".into(), value_zh: fmt_seq(&good), band_zh: None });
        }
        findings.push(Finding {
            id: "chain:arm_first".into(),
            kind: FindingKind::BadHabit,
            title_zh: format!("上手揮拍時手臂先發力，軀幹轉動晚了約 {lag:.0} 毫秒"),
            situation_zh: format!("正手上手擊球（殺球、高遠、切球），共 {n_s} 次"),
            metrics,
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec![
                "發力鏈斷在軀幹：力量沒有從腳、髖傳到手，只靠手臂甩".into(),
                "後果：球速上不去、肩膀與手肘負擔大".into(),
            ],
            cue: Some(Advice { text_zh: "「先轉髖、胸口轉向網，手臂最後才甩出去」".into(), risk: MisuseRisk::Medium, safety: false }),
            practice: Some(Advice { text_zh: "徒手揮拍：側身站好，先轉髖再轉肩、最後甩手，慢動作 10 次再加速 10 次；可以錄側面對照".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some("峰值順序：骨盆 → 軀幹 → 上臂 → 手肘 → 手腕，每段間隔約 20–40 毫秒（暫定）".into()),
            clips: bad.iter().take(5).map(|s| ClipRef { t_us: s.t_hit - 800_000, note_zh: Some(format!("軀幹比手臂晚 {:.0} ms", s.ms[1] - s.ms[2].min(s.ms[3]))) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: bad.len() as u32, n_seen: seen, p0: 0.2 }, n_unseen: unclear, is_risk: false },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 0,
        });
    } else if seen >= 4 && good.len() as u32 == seen {
        findings.push(Finding {
            id: "chain:good".into(),
            kind: FindingKind::Strength,
            title_zh: "上手揮拍的發力順序正確".into(),
            situation_zh: if unclear > 0 { format!("正手上手擊球，共 {n_s} 次（{unclear} 次分不出先後，不列入）") } else { format!("正手上手擊球，共 {n_s} 次") },
            metrics: vec![MetricLine { label_zh: "峰值時間（毫秒）".into(), value_zh: fmt_seq(&good), band_zh: None }],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec!["力量由下往上傳，這是球速與省力的基礎".into()],
            cue: Some(Advice { text_zh: "「照現在的順序」".into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice { text_zh: "維持：熱身時 10 次慢動作揮拍".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some("維持".into()),
            clips: good.iter().take(3).map(|s| ClipRef { t_us: s.t_hit - 800_000, note_zh: None }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: seen, n_seen: seen, p0: 0.5 }, n_unseen: unclear, is_risk: false },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 0,
        });
    }
    write_json(&job.out("findings.json"), &findings)?;
    let ok_rate = sequence_ok_rate(good.len() as u32, n_s, unclear);
    let all: Vec<&Seq> = seqs.iter().collect();
    let mut res = PluginResult::ok()
        .message(format!("{} 次正手上手擊球，量到 {n_s} 次；順序正確 {}、手臂先發力 {}、分不出先後 {unclear}", my_overheads.len(), good.len(), bad.len()))
        .metric("kinetic.n_swings", n_s as f64)
        .metric("kinetic.sequence_ok_rate", ok_rate)
        .metric("kinetic.trunk_minus_arm_ms", mean(&all, 1) - mean(&all, 2))
        .metric("kinetic.pelvis_to_trunk_ms", mean(&all, 1) - mean(&all, 0));
    if frame_ms > TOL_MS {
        res = res.message(format!(
            "低於建議幀率（{:.0} fps，一幀 {frame_ms:.0} ms）：峰值時間差要超過一幀才算分得出先後；建議用 120 fps 以上的慢動作",
            store.fps
        ));
    }
    if n_s > 0 && bad.is_empty() && good.is_empty() {
        // 每一拍都分不出先後：這次無法提供，舊的結論保留但不重新確認
        res.unverifiable = vec!["chain:arm_first".into(), "chain:good".into()];
        res = res.message(format!("{n_s} 次揮拍的峰值時間差都小於一幀，發力鏈順序這次無法提供"));
    }
    res.findings_file = Some("findings.json".into());
    Ok(res)
}

/// 順序正確的比例：分母只算分得出先後的揮拍（分不出來的不算錯）；一拍都分不出來就沒有這個數字（NaN 不會寫進結果）
fn sequence_ok_rate(good: u32, n_s: u32, unclear: u32) -> f64 {
    let seen = n_s.saturating_sub(unclear);
    if seen == 0 {
        f64::NAN
    } else {
        good as f64 / seen as f64
    }
}

#[derive(Debug, PartialEq)]
enum Order {
    ArmFirst,
    Ok,
    /// 分得出來、不是手臂先，但骨盆比軀幹晚（不算順序對，也不算手臂先）
    PelvisLate,
    Unclear,
}

/// 一次揮拍的峰值順序（ms：骨盆、軀幹、上臂、手肘、手腕，相對擊球）。
/// 教練最在意近端先、遠端後：軀幹要在上臂／手肘之前，骨盆不晚於軀幹（遠端各段的先後量測誤差較大，不列入）。
/// 時間差至少要超過一幀（和 10 ms 取大）才分得出先後；幀率夠高（一幀 ≤ 10 ms）時沿用原本的判斷：
/// 沒有明確的「手臂先」就算順序對；幀率低時要明確分得出「軀幹在前」才算對，分不出來就是 Unclear（不下結論）。
fn classify(ms: &[f64; 5], frame_ms: f64) -> Order {
    let tol = TOL_MS.max(frame_ms);
    let arm = ms[2].min(ms[3]);
    if arm + tol < ms[1] {
        return Order::ArmFirst;
    }
    if ms[1] + tol < ms[0] {
        return Order::PelvisLate;
    }
    if frame_ms <= TOL_MS || ms[1] + tol < arm {
        Order::Ok
    } else {
        Order::Unclear
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn unclear_swings_are_neither_right_nor_wrong() {
        // 30 fps：10 拍裡 8 拍分不出先後、2 拍順序對 → 100%，不是 20%
        assert_eq!(super::sequence_ok_rate(2, 10, 8), 1.0);
        assert_eq!(super::sequence_ok_rate(1, 4, 0), 0.25);
        // 全部分不出來：沒有這個數字（不是 0%）
        assert!(super::sequence_ok_rate(0, 5, 5).is_nan());
        assert!(super::sequence_ok_rate(0, 0, 0).is_nan());
    }

    use super::*;

    /// 240 fps（一幀約 4 ms）：軀幹比手臂晚 20 ms 就是手臂先發力。
    /// 30 fps（一幀 33 ms）：同樣 20 ms 分不出先後，不能下結論（以前 30 fps 會被擋下不跑；現在照算但不亂判）。
    #[test]
    fn low_frame_rate_does_not_invent_an_order() {
        let arm_first = [-120.0, -60.0, -80.0, -70.0, -10.0];
        assert_eq!(classify(&arm_first, 1000.0 / 240.0), Order::ArmFirst);
        assert_eq!(classify(&arm_first, 1000.0 / 30.0), Order::Unclear);
        // 明確的正確順序（軀幹比手臂早 60 ms）30 fps 也看得出來
        let ok = [-160.0, -120.0, -60.0, -50.0, -10.0];
        assert_eq!(classify(&ok, 1000.0 / 30.0), Order::Ok);
        assert_eq!(classify(&ok, 1000.0 / 240.0), Order::Ok);
        // 差不多同時：240 fps 沿用舊規則算對；30 fps 分不出來
        let same = [-100.0, -80.0, -78.0, -75.0, -10.0];
        assert_eq!(classify(&same, 1000.0 / 240.0), Order::Ok);
        assert_eq!(classify(&same, 1000.0 / 30.0), Order::Unclear);
    }
}
