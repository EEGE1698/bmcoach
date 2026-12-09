//! 外掛：球拍與擊球點（需要球拍的 3D 位置）。
//!
//! 球拍 5 點：握柄尾、拍喉、拍頭頂、拍框左、拍框右。拍面中心＝拍頭頂與兩側的平均。
//! - 擊球點前後：上手擊球時，拍面中心相對持拍側肩膀，在面向方向上的距離（理想在前上方）
//! - 拍頭速度：擊球瞬間拍面中心的速度
//! 球拍點要由姿態模型提供（感知格式的 `racket` 欄位）；目前的影片轉骨架外掛還沒有球拍模型。

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::{IdentityFile, StrokeTypesFile};
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::math::V3;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::pose3d::Pose3Store;
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;
use serde_json::Value;

const BEHIND_M: f64 = 0.05;

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let Some(r3p) = job.input_path("racket3d") else {
        write_json(&job.out("findings.json"), &Vec::<Finding>::new())?;
        let mut r = PluginResult::ok().message("只有單機位的球拍點：擊球點前後要兩支機位才量得到");
        r.findings_file = Some("findings.json".into());
        return Ok(r);
    };
    let r3: Value = read_json(&r3p)?;
    let ident: IdentityFile = read_json(&job.require_path(kinds::IDENTITY)?)?;
    let me = ident.me;
    let right = ident.handedness != bm_core::court::Handedness::Left;
    let st: StrokeTypesFile = read_json(&job.require_path(kinds::STROKE_TYPES)?)?;
    let p3 = Pose3Store::read_from(&job.require_path(kinds::POSE3D)?).map_err(|e| format!("讀 3D 骨架失敗：{e}"))?;
    let tr = p3.track(me).ok_or(format!("3D 骨架裡沒有編號 {me}"))?;
    let frames: Vec<(i64, [Option<V3>; 5])> = r3["frames"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|f| f["track"].as_u64() == Some(me as u64))
                .filter_map(|f| {
                    let t = f["t_us"].as_i64()?;
                    let pts = f["pts"].as_array()?;
                    let get = |i: usize| -> Option<V3> {
                        let p = pts.get(i)?.as_array()?;
                        Some([p.first()?.as_f64()?, p.get(1)?.as_f64()?, p.get(2)?.as_f64()?])
                    };
                    Some((t, [get(0), get(1), get(2), get(3), get(4)]))
                })
                .collect()
        })
        .unwrap_or_default();
    if frames.is_empty() {
        return Err("球拍 3D 資料裡沒有你".into());
    }
    let head = |p: &[Option<V3>; 5]| -> Option<V3> {
        let (a, b, c) = (p[2]?, p[3]?, p[4]?);
        Some([(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0])
    };
    let at = |t: i64| -> Option<usize> {
        let i = frames.partition_point(|f| f.0 < t);
        [i.saturating_sub(1), i.min(frames.len() - 1)].into_iter().min_by_key(|&k| (frames[k].0 - t).abs()).filter(|&k| (frames[k].0 - t).abs() < 20_000)
    };
    let sh = if right { Joint::RightShoulder } else { Joint::LeftShoulder };
    struct C {
        t: i64,
        fwd: f64,
        height: f64,
        speed: f64,
        label: String,
    }
    let mut cs = Vec::new();
    for s in st.strokes.iter().filter(|s| s.hitter == Some(me) && s.overhead == Some(true) && s.hand.as_deref() != Some("backhand")) {
        let Some(k) = at(s.t_us) else { continue };
        let Some(hc) = head(&frames[k].1) else { continue };
        let f = p3.frame_at(s.t_us);
        let (Some(shp), Some(pel)) = (tr.joint(f, sh).seen().copied(), tr.mid(f, Joint::LeftHip, Joint::RightHip).seen().copied()) else { continue };
        // 面向：往球網（近端的人面向 +y）
        let facing = if pel[1] < 0.0 { 1.0 } else { -1.0 };
        let fwd = (hc[1] - shp[1]) * facing;
        let speed = match (k.checked_sub(2).and_then(|a| head(&frames[a].1).map(|p| (frames[a].0, p))), frames.get(k + 2).and_then(|b| head(&b.1).map(|p| (b.0, p)))) {
            (Some((ta, a)), Some((tb, b))) if tb > ta => ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2) + (b[2] - a[2]).powi(2)).sqrt() / ((tb - ta) as f64 / 1e6),
            _ => f64::NAN,
        };
        cs.push(C { t: s.t_us, fwd, height: hc[2], speed, label: s.label_zh.clone() });
    }
    let n = cs.len() as u32;
    let behind: Vec<&C> = cs.iter().filter(|c| c.fwd < BEHIND_M).collect();
    let mut findings = Vec::new();
    if !behind.is_empty() {
        let good: Vec<&C> = cs.iter().filter(|c| c.fwd >= BEHIND_M).collect();
        let avg = |v: &[&C]| if v.is_empty() { f64::NAN } else { v.iter().map(|c| c.fwd).sum::<f64>() / v.len() as f64 };
        let mut metrics = vec![MetricLine {
            label_zh: "擊球點在肩膀前方".into(),
            value_zh: format!("這幾拍平均 {:+.0} cm（{}/{n} 次在後面）", avg(&behind) * 100.0, behind.len()),
            band_zh: Some(format!("暫定：至少在前方 {:.0} cm", BEHIND_M * 100.0)),
        }];
        if !good.is_empty() {
            metrics.push(MetricLine { label_zh: "你打得對的幾拍".into(), value_zh: format!("平均 {:+.0} cm", avg(&good) * 100.0), band_zh: None });
        }
        findings.push(Finding {
            id: "racket:contact_behind".into(),
            kind: FindingKind::BadHabit,
            title_zh: "上手擊球的擊球點在頭後方".into(),
            situation_zh: format!("正手上手擊球，共 {n} 次"),
            metrics,
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec!["常見原因：到位太慢、沒退到球的後面，只好往後仰著打".into(), "後果：出不了力、球路容易被看穿，肩膀負擔大".into()],
            cue: Some(Advice { text_zh: "「讓球在你的前上方，像要往前抓住它」".into(), risk: MisuseRisk::Medium, safety: false }),
            practice: Some(Advice { text_zh: "高吊球定點 20 球，地上放標記：擊球瞬間球要在前腳上方".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some(format!("擊球點都在肩膀前方 {:.0} cm 以上（暫定）", BEHIND_M * 100.0)),
            clips: behind.iter().take(5).map(|c| ClipRef { t_us: c.t - 800_000, note_zh: Some(format!("{}，{:+.0} cm", c.label, c.fwd * 100.0)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: behind.len() as u32, n_seen: n, p0: 0.2 }, n_unseen: 0, is_risk: false },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 1,
        });
    }
    write_json(&job.out("findings.json"), &findings)?;
    let mean = |f: &dyn Fn(&C) -> f64| { let v: Vec<f64> = cs.iter().map(f).filter(|x| x.is_finite()).collect(); if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 } };
    let mut res = PluginResult::ok()
        .message(summary_message(n, mean(&|c| c.fwd), mean(&|c| c.height), mean(&|c| c.speed)))
        .metric("racket.contact_forward_m", mean(&|c| c.fwd))
        .metric("racket.contact_height_m", mean(&|c| c.height))
        .metric("racket.head_speed_mps", mean(&|c| c.speed))
        .metric("racket.contact_behind_rate", if n > 0 { behind.len() as f64 / n as f64 } else { f64::NAN });
    res.findings_file = Some("findings.json".into());
    Ok(res)
}

/// 執行結果的一句話。量不到的項目（沒有擊球、拍面點不齊所以算不出速度）不寫，不能印出 NaN。
fn summary_message(n: u32, fwd_m: f64, height_m: f64, speed_mps: f64) -> String {
    if n == 0 {
        return "這次沒有量到你的正手上手擊球".into();
    }
    let mut parts = Vec::new();
    if fwd_m.is_finite() {
        parts.push(format!("擊球點平均在肩膀前方 {:+.0} cm", fwd_m * 100.0));
    }
    if height_m.is_finite() {
        parts.push(format!("高 {height_m:.2} m"));
    }
    if speed_mps.is_finite() {
        parts.push(format!("拍頭速度約 {speed_mps:.0} m/s"));
    } else {
        parts.push("拍頭速度量不到（擊球前後的拍面點不齊）".into());
    }
    format!("{n} 次正手上手擊球：{}", parts.join("、"))
}

#[cfg(test)]
mod tests {
    use super::summary_message;

    #[test]
    fn message_never_shows_nan() {
        for (n, f, h, s) in [(0, f64::NAN, f64::NAN, f64::NAN), (3, 0.2, 2.6, f64::NAN), (3, 0.2, 2.6, 41.0)] {
            let m = summary_message(n, f, h, s);
            assert!(!m.contains("NaN") && !m.contains("inf"), "{m}");
        }
        assert!(summary_message(3, 0.2, 2.6, 41.0).contains("41 m/s"));
        assert!(summary_message(3, 0.2, 2.6, f64::NAN).contains("量不到"));
    }
}
