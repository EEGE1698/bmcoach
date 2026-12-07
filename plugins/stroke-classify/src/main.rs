//! 外掛：球種分類（殺、高遠、切、挑、網前、平抽）與正反手。
//!
//! 有球的 3D 軌跡時：用含空氣阻力的模型擬合每一拍的初速，看出手角度、速度、擊球高度、落點深度。
//! 只有單機位時：用擊球者與接球者在球場上的位置、擊球時手腕是否高於頭、飛行時間粗分（可信度較低）。

use bm_core::court::{Handedness, FRONT_MAX_FROM_NET, REAR_MIN_FROM_NET};
use bm_core::files::{CourtMapFile, HitsFile, IdentityFile, Shuttle3dFile, StrokeRec, StrokeTypesFile};
use bm_core::math::{apply_h, V2, V3};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::pose3d::Pose3Store;
use bm_core::posestore::PoseStore;
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;

fn main() {
    plugin_main(run)
}

fn label_zh(s: &str) -> &'static str {
    match s {
        "smash" => "殺球",
        "clear" => "高遠球",
        "drop" => "切球／吊球",
        "lift" => "挑球",
        "net" => "網前小球",
        "drive" => "平抽",
        "push" => "推球",
        _ => "不確定",
    }
}

fn depth_zone(y_from_net: f64) -> &'static str {
    if y_from_net <= FRONT_MAX_FROM_NET {
        "front"
    } else if y_from_net >= REAR_MIN_FROM_NET {
        "rear"
    } else {
        "mid"
    }
}

fn zone_zh(depth: &str, x: f64, near: bool) -> String {
    // 從球員自己面向球網看的左右（近端的人面向 +y，右邊是 +x）
    let right = if near { x > 0.0 } else { x < 0.0 };
    let lr = if x.abs() < 0.6 { "中" } else if right { "右" } else { "左" };
    let d = match depth {
        "front" => "前場",
        "rear" => "後場",
        _ => "中場",
    };
    format!("{d}{lr}")
}

/// 3D 規則。p0：擊球點、v0：初速、land：落點、near：擊球者在近端。
fn classify3d(p0: V3, v0: V3, land: V2, near: bool) -> (&'static str, f64) {
    let horiz = (v0[0] * v0[0] + v0[1] * v0[1]).sqrt();
    let speed = (horiz * horiz + v0[2] * v0[2]).sqrt();
    let elev = v0[2].atan2(horiz).to_degrees();
    let from = depth_zone(p0[1].abs());
    let to = depth_zone(land[1].abs());
    let crossed = (p0[1] < 0.0) != (land[1] < 0.0);
    let _ = near;
    if !crossed {
        return ("unknown", 0.3);
    }
    if p0[2] > 1.9 {
        // 殺球：往下壓、或幾乎平的但非常快（高遠球是往上、切球很慢）
        if (elev < -5.0 && speed > 18.0) || (elev < 5.0 && speed > 35.0) {
            return ("smash", 0.85);
        }
        return match to {
            "rear" => ("clear", 0.8),
            "front" => ("drop", 0.8),
            _ => if elev > 5.0 { ("clear", 0.6) } else { ("drop", 0.6) },
        };
    }
    // 下手或中段擊球：落在前場＝網前／擋網；往上又深＝挑球；從前場往下壓＝推球；其餘平抽
    if to == "front" {
        return ("net", 0.75);
    }
    if elev > 12.0 {
        return ("lift", 0.8);
    }
    if from == "front" && elev <= 0.0 {
        return ("push", 0.6);
    }
    ("drive", 0.7)
}


fn run(job: &Job) -> Result<PluginResult, String> {
    let hits: HitsFile = read_json(&job.require_path(kinds::HITS)?)?;
    let ident: Option<IdentityFile> = job.input_path(kinds::IDENTITY).map(|p| read_json(&p)).transpose()?;
    let me = ident.as_ref().map(|i| i.me);
    let hand_of = |id: u32| if Some(id) == me && ident.as_ref().is_some_and(|i| i.handedness == Handedness::Left) { -1.0 } else { 1.0 };
    let s3: Option<Shuttle3dFile> = job.input_path(kinds::SHUTTLE3D).map(|p| read_json(&p)).transpose()?;
    let p3: Option<Pose3Store> = job.input_path(kinds::POSE3D).map(|p| Pose3Store::read_from(&p)).transpose().map_err(|e| format!("讀 3D 骨架失敗：{e}"))?;
    let p2: Option<PoseStore> = job.input_path(kinds::POSE2D).map(|p| PoseStore::read_from(&p)).transpose().map_err(|e| format!("讀骨架失敗：{e}"))?;
    let cmap: Option<CourtMapFile> = job.input_path(kinds::COURT_MAP).map(|p| read_json(&p)).transpose()?;

    let mut out = Vec::new();
    let mut n3 = 0;
    for (i, h) in hits.hits.iter().enumerate() {
        let next = hits.hits.get(i + 1).filter(|n| n.t_us - h.t_us < 3_000_000);
        let mut rec = StrokeRec {
            t_us: h.t_us,
            hitter: h.hitter,
            stroke: "unknown".into(),
            label_zh: String::new(),
            hand: None,
            overhead: None,
            from_court: None,
            from_zone_zh: None,
            land_court: None,
            land_zone_zh: None,
            conf: 0.3,
            method: "2d".into(),
            speed_mps: None,
            elev_deg: None,
            contact_h_m: None,
        };
        // 正反手、上手：3D 骨架優先
        if let (Some(p3), Some(hid)) = (&p3, h.hitter) {
            if let Some(tr) = p3.track(hid) {
                let f = p3.frame_at(h.t_us);
                let (wj, nose) = if hand_of(hid) > 0.0 { (Joint::RightWrist, Joint::Nose) } else { (Joint::LeftWrist, Joint::Nose) };
                if let (Some(w), Some(pel), Some(ls), Some(rs)) = (tr.joint(f, wj).seen(), tr.mid(f, Joint::LeftHip, Joint::RightHip).seen(), tr.joint(f, Joint::LeftShoulder).seen(), tr.joint(f, Joint::RightShoulder).seen()) {
                    // 身體右方向＝左肩 → 右肩
                    let right = [rs[0] - ls[0], rs[1] - ls[1]];
                    let lat = (w[0] - pel[0]) * right[0] + (w[1] - pel[1]) * right[1];
                    rec.hand = Some(if lat * hand_of(hid) >= 0.0 { "forehand" } else { "backhand" }.into());
                    rec.from_court = Some([pel[0], pel[1]]);
                }
                if let (Some(w), Some(no)) = (tr.joint(f, wj).seen(), tr.joint(f, nose).seen()) {
                    rec.overhead = Some(w[2] > no[2]);
                }
            }
        }
        // 3D 軌跡：找擊球後開始的那一段
        let seg = s3.as_ref().and_then(|s| s.segments.iter().find(|g| g.t_us.first().is_some_and(|t0| *t0 >= h.t_us - 40_000 && *t0 <= h.t_us + 150_000)));
        if let Some(seg) = seg {
            let ts: Vec<f64> = seg.t_us.iter().map(|t| (*t - seg.t_us[0]) as f64 / 1e6).collect();
            if let Some(fit) = bm_shuttle::fit(&ts, &seg.xyz) {
                // 往後推到落地（z = 0），最多 4 秒
                let mut land = None;
                let mut tt = 0.0;
                while tt < 4.0 {
                    let Some(p) = fit.position_at(tt) else { break };
                    if p[2] <= 0.0 && tt > 0.05 {
                        land = Some([p[0], p[1]]);
                        break;
                    }
                    tt += 0.01;
                }
                if let Some(land) = land {
                    let near = fit.p0[1] < 0.0;
                    let (s, c) = classify3d(fit.p0, fit.v0, land, near);
                    rec.stroke = s.into();
                    rec.conf = c;
                    rec.method = "3d".into();
                    let horiz = (fit.v0[0].powi(2) + fit.v0[1].powi(2)).sqrt();
                    rec.speed_mps = Some((horiz * horiz + fit.v0[2] * fit.v0[2]).sqrt());
                    rec.elev_deg = Some(fit.v0[2].atan2(horiz).to_degrees());
                    rec.contact_h_m = Some(fit.p0[2]);
                    // 擊球區用球員的位置（骨盆）；沒有 3D 骨架才用擊球點
                    let fc = rec.from_court.unwrap_or([fit.p0[0], fit.p0[1]]);
                    rec.from_court = Some(fc);
                    rec.from_zone_zh = Some(zone_zh(depth_zone(fc[1].abs()), fc[0], near));
                    rec.land_court = Some(land);
                    rec.land_zone_zh = Some(zone_zh(depth_zone(land[1].abs()), land[0], !near));
                    if rec.overhead.is_none() {
                        rec.overhead = Some(fit.p0[2] > 1.9);
                    }
                    n3 += 1;
                }
            }
        }
        // 單機位：用位置、飛行時間、手腕高度粗分
        if rec.method == "2d" {
            if let (Some(p2), Some(cm), Some(hid)) = (&p2, &cmap, h.hitter) {
                let pos_at = |id: u32, t: i64| -> Option<V2> {
                    let tr = p2.track(id)?;
                    let f = p2.frame_at(t);
                    let l = tr.joint(f, Joint::LeftAnkle, 0.3).seen().copied();
                    let r = tr.joint(f, Joint::RightAnkle, 0.3).seen().copied();
                    let px = match (l, r) {
                        (Some(a), Some(b)) => [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
                        (Some(a), None) | (None, Some(a)) => a,
                        _ => return None,
                    };
                    apply_h(&cm.h_image_to_court, px)
                };
                let from = pos_at(hid, h.t_us);
                let to = next.and_then(|n| n.hitter.and_then(|id| pos_at(id, n.t_us)));
                if rec.overhead.is_none() {
                    if let Some(tr) = p2.track(hid) {
                        let f = p2.frame_at(h.t_us);
                        let w = tr.joint(f, Joint::RightWrist, 0.3).seen().copied().or(tr.joint(f, Joint::LeftWrist, 0.3).seen().copied());
                        if let (Some(w), Some(no)) = (w, tr.joint(f, Joint::Nose, 0.3).seen()) {
                            rec.overhead = Some(w[1] < no[1]);
                        }
                    }
                }
                if let (Some(fp), Some(tp)) = (from, to) {
                    let flight = next.map(|n| (n.t_us - h.t_us) as f64 / 1e6).unwrap_or(1.0);
                    let fz = depth_zone(fp[1].abs());
                    let tz = depth_zone(tp[1].abs());
                    let oh = rec.overhead.unwrap_or(false);
                    let s = if oh && flight < 0.75 {
                        "smash"
                    } else if oh && tz == "rear" {
                        "clear"
                    } else if oh {
                        "drop"
                    } else if fz == "front" && tz == "rear" {
                        "lift"
                    } else if fz == "front" && tz == "front" {
                        "net"
                    } else if flight < 0.9 {
                        "drive"
                    } else {
                        "lift"
                    };
                    rec.stroke = s.into();
                    rec.conf = 0.5;
                    let near = fp[1] < 0.0;
                    rec.from_court = Some(fp);
                    rec.from_zone_zh = Some(zone_zh(fz, fp[0], near));
                    rec.land_court = Some(tp);
                    rec.land_zone_zh = Some(zone_zh(tz, tp[0], !near));
                }
            }
        }
        rec.label_zh = label_zh(&rec.stroke).to_string();
        out.push(rec);
    }
    let known = out.iter().filter(|r| r.stroke != "unknown").count();
    let mine: Vec<&StrokeRec> = out.iter().filter(|r| me.is_some() && r.hitter == me && r.stroke != "unknown").collect();
    let share = |k: &str| if mine.is_empty() { f64::NAN } else { mine.iter().filter(|r| r.stroke == k).count() as f64 / mine.len() as f64 };
    let attack = if mine.is_empty() { f64::NAN } else { mine.iter().filter(|r| matches!(r.stroke.as_str(), "smash" | "drop" | "net" | "push")).count() as f64 / mine.len() as f64 };
    let bh = mine.iter().filter(|r| r.hand.is_some()).count();
    let bh_rate = if bh == 0 { f64::NAN } else { mine.iter().filter(|r| r.hand.as_deref() == Some("backhand")).count() as f64 / bh as f64 };
    write_json(&job.out("stroke_types.json"), &StrokeTypesFile { me, strokes: out.clone() })?;
    let mut summary: Vec<String> = ["smash", "clear", "drop", "lift", "net", "drive", "push"]
        .iter()
        .filter_map(|k| {
            let c = mine.iter().filter(|r| r.stroke == *k).count();
            (c > 0).then(|| format!("{} {c}", label_zh(k)))
        })
        .collect();
    if summary.is_empty() {
        summary.push("（還沒指定哪個是你）".into());
    }
    let q = if n3 > 0 { 0.8 } else { 0.5 };
    let mut res = PluginResult::ok()
        .produce(kinds::STROKE_TYPES, "stroke_types.json", q, known as f64 / out.len().max(1) as f64, known as u64)
        .message(format!("{} 拍分出球種 {known} 拍（3D {n3}、粗分 {}）；你：{}", out.len(), known.saturating_sub(n3), summary.join("、")))
        .metric("strokes.n_me", mine.len() as f64)
        .metric("strokes.attack_ratio", attack)
        .metric("strokes.backhand_rate", bh_rate);
    for k in ["smash", "clear", "drop", "lift", "net", "drive"] {
        res = res.metric(&format!("strokes.share.{k}"), share(k));
    }
    Ok(res)
}
