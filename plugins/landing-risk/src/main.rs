//! 外掛：跨步落地與膝蓋風險（需要 3D 骨架）。
//!
//! 找出每次跨步落地（前腳水平速度從快變慢、步幅夠大、腳已著地），在落地後 0.15 秒內量：
//! - 膝內扣：前腳在「垂直於跨步方向」的平面上，膝蓋偏離髖–踝連線往身體中線的角度
//! - 落地太硬：膝蓋幾乎打直（屈膝角 > 160°）
//! - 膝超過腳尖：沿跨步方向膝蓋在腳尖前多少
//! 風險類只要出現一次就提醒（§10.5），門檻都是暫定值。

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::IdentityFile;
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::math::V3;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::pose3d::{Pose3Store, Track3};
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;
use bm_kin::kin3d::{angle_at, smooth};

const VALGUS_DEG: f64 = 8.0;
const STIFF_DEG: f64 = 160.0;
const KNEE_OVER_TOE_M: f64 = 0.10;

fn main() {
    plugin_main(run)
}

struct Landing {
    t_us: i64,
    lead_right: bool,
    valgus_deg: f64,
    knee_flex_deg: f64,
    knee_over_toe_m: f64,
}

fn horiz_speed(tr: &Track3, times: &[i64], j: Joint) -> Vec<Option<f64>> {
    let n = times.len();
    let p: Vec<Option<V3>> = (0..n).map(|f| tr.joint(f, j).seen().copied()).collect();
    let raw: Vec<Option<f64>> = (0..n)
        .map(|i| {
            if i == 0 || i + 1 >= n {
                return None;
            }
            let dt = (times[i + 1] - times[i - 1]) as f64 / 1e6;
            match (p[i - 1], p[i + 1]) {
                (Some(a), Some(b)) if dt > 0.0 => Some(((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() / dt),
                _ => None,
            }
        })
        .collect();
    smooth(&raw, 2)
}

/// 額狀面投影角（FPPA，度）：在垂直於跨步方向的平面上，大腿與小腿偏離一直線的角度。
/// 正值＝膝蓋偏向身體中線（內扣），負值＝偏外。
fn valgus(hip: V3, knee: V3, ankle: V3, step_dir: [f64; 2], medial: [f64; 2]) -> f64 {
    let lat = [-step_dir[1], step_dir[0]];
    let proj = |p: V3| -> [f64; 2] { [p[0] * lat[0] + p[1] * lat[1], p[2]] };
    let (h, k, a) = (proj(hip), proj(knee), proj(ankle));
    let u = [h[0] - k[0], h[1] - k[1]];
    let v = [a[0] - k[0], a[1] - k[1]];
    let (nu, nv) = ((u[0] * u[0] + u[1] * u[1]).sqrt(), (v[0] * v[0] + v[1] * v[1]).sqrt());
    if nu < 1e-6 || nv < 1e-6 {
        return 0.0;
    }
    let theta = ((u[0] * v[0] + u[1] * v[1]) / (nu * nv)).clamp(-1.0, 1.0).acos().to_degrees();
    let dev = 180.0 - theta;
    let s = if (a[1] - h[1]).abs() > 1e-6 { (k[1] - h[1]) / (a[1] - h[1]) } else { 0.5 };
    let offset = k[0] - (h[0] + s * (a[0] - h[0]));
    let m_l = medial[0] * lat[0] + medial[1] * lat[1];
    if offset * m_l >= 0.0 {
        dev
    } else {
        -dev
    }
}

/// 膝蓋是否對準腳尖：髖–踝連線與腳的方向（腳跟 → 腳尖）構成一個鉛直面，
/// 膝蓋偏離這個面往身體中線的角度（度）＝內扣。跟跨步方向無關，比投影角穩。
fn knee_track(hip: V3, knee: V3, ankle: V3, foot: [f64; 2], medial: [f64; 2]) -> Option<f64> {
    let ha = [hip[0] - ankle[0], hip[1] - ankle[1], hip[2] - ankle[2]];
    let f = [foot[0], foot[1], 0.0];
    let n = [ha[1] * f[2] - ha[2] * f[1], ha[2] * f[0] - ha[0] * f[2], ha[0] * f[1] - ha[1] * f[0]];
    let nn = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if nn < 1e-6 {
        return None;
    }
    let d = ((knee[0] - ankle[0]) * n[0] + (knee[1] - ankle[1]) * n[1] + (knee[2] - ankle[2]) * n[2]) / nn;
    let msign = if medial[0] * n[0] + medial[1] * n[1] >= 0.0 { 1.0 } else { -1.0 };
    let thigh = ((hip[0] - knee[0]).powi(2) + (hip[1] - knee[1]).powi(2) + (hip[2] - knee[2]).powi(2)).sqrt().max(1e-6);
    Some((d * msign / thigh).clamp(-1.0, 1.0).asin().to_degrees())
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let store = Pose3Store::read_from(&job.require_path(kinds::POSE3D)?).map_err(|e| format!("讀 3D 骨架失敗：{e}"))?;
    let me = job.input_path(kinds::IDENTITY).map(|p| read_json::<IdentityFile>(&p)).transpose()?.map(|i| i.me).ok_or("還沒指定哪個是你")?;
    let tr = store.track(me).ok_or(format!("3D 骨架裡沒有編號 {me}"))?;
    let t = &store.times_us;
    let n = t.len();
    let fps = store.fps.max(1.0);
    let win = (0.15 * fps).round() as usize;
    let mut landings = Vec::new();
    for (lead_right, ank, knee, hip, toe, other_ank) in [
        (true, Joint::RightAnkle, Joint::RightKnee, Joint::RightHip, Joint::RightBigToe, Joint::LeftAnkle),
        (false, Joint::LeftAnkle, Joint::LeftKnee, Joint::LeftHip, Joint::LeftBigToe, Joint::RightAnkle),
    ] {
        let sp = horiz_speed(tr, t, ank);
        let mut i = 1;
        while i < n {
            // 移動中（> 1 m/s）→ 停下（< 0.25 m/s）
            if sp[i].is_some_and(|v| v > 1.0) {
                let start = i;
                let mut j = i;
                while j < n && !sp[j].is_some_and(|v| v < 0.25) {
                    j += 1;
                }
                if j >= n {
                    break;
                }
                let (Some(a0), Some(a1)) = (tr.joint(start.saturating_sub((0.25 * fps) as usize), ank).seen().copied(), tr.joint(j, ank).seen().copied()) else {
                    i = j + 1;
                    continue;
                };
                let step = [a1[0] - a0[0], a1[1] - a0[1]];
                let len = (step[0] * step[0] + step[1] * step[1]).sqrt();
                let front = tr.joint(j, other_ank).seen().map_or(false, |o| (a1[0] - o[0]) * step[0] + (a1[1] - o[1]) * step[1] > 0.2 * len);
                // 只看前場、中場的跨步（離網 3.2 m 內）：後場落地是另一種情境
                if len > 0.35 && a1[2] < 0.18 && front && a1[1].abs() < 3.2 {
                    let dir = [step[0] / len, step[1] / len];
                    let (mut vmax, mut flex_min, mut kot_max) = (f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
                    for f in j..(j + win).min(n) {
                        let (Some(h), Some(k), Some(a)) = (tr.joint(f, hip).seen().copied(), tr.joint(f, knee).seen().copied(), tr.joint(f, ank).seen().copied()) else { continue };
                        let pel = tr.mid(f, Joint::LeftHip, Joint::RightHip).seen().copied().unwrap_or(h);
                        let medial = [pel[0] - h[0], pel[1] - h[1]];
                        let heel = if lead_right { Joint::RightHeel } else { Joint::LeftHeel };
                        let v = match (tr.joint(f, toe).seen().copied(), tr.joint(f, heel).seen().copied()) {
                            (Some(tp), Some(hl)) => knee_track(h, k, a, [tp[0] - hl[0], tp[1] - hl[1]], medial).unwrap_or_else(|| valgus(h, k, a, dir, medial)),
                            _ => valgus(h, k, a, dir, medial),
                        };
                        vmax = vmax.max(v);
                        if let Some(fl) = angle_at(h, k, a) {
                            flex_min = flex_min.min(fl);
                        }
                        if let Some(tp) = tr.joint(f, toe).seen().copied() {
                            kot_max = kot_max.max((k[0] - tp[0]) * dir[0] + (k[1] - tp[1]) * dir[1]);
                        }
                    }
                    if vmax.is_finite() {
                        landings.push(Landing { t_us: t[j], lead_right, valgus_deg: vmax, knee_flex_deg: flex_min, knee_over_toe_m: kot_max });
                    }
                }
                i = j + (0.3 * fps) as usize;
                continue;
            }
            i += 1;
        }
    }
    landings.sort_by_key(|l| l.t_us);
    let n_l = landings.len() as u32;
    let bad: Vec<&Landing> = landings.iter().filter(|l| l.valgus_deg > VALGUS_DEG).collect();
    let stiff: Vec<&Landing> = landings.iter().filter(|l| l.knee_flex_deg > STIFF_DEG).collect();
    let kot: Vec<&Landing> = landings.iter().filter(|l| l.knee_over_toe_m > KNEE_OVER_TOE_M).collect();
    let mut findings = Vec::new();
    let side = |l: &Landing| if l.lead_right { "右腳" } else { "左腳" };
    if !bad.is_empty() {
        let worst = bad.iter().map(|l| l.valgus_deg).fold(0.0, f64::max);
        findings.push(Finding {
            id: "landing:valgus".into(),
            kind: FindingKind::Risk,
            title_zh: "跨步落地時膝蓋往內扣".into(),
            situation_zh: format!("跨步落地後 0.15 秒內（共 {n_l} 次跨步）"),
            metrics: vec![
                MetricLine { label_zh: "內扣次數".into(), value_zh: format!("{}/{n_l} 次", bad.len()), band_zh: Some(format!("暫定門檻 {VALGUS_DEG:.0}°")) },
                MetricLine { label_zh: "最大內扣角度".into(), value_zh: format!("{worst:.0}°"), band_zh: None },
            ],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec!["常見原因：臀中肌力量不足、落地時重心偏內、腳尖方向跟膝蓋不一致".into(), "膝內扣會增加前十字韌帶與髕股關節的負擔".into()],
            cue: Some(Advice { text_zh: "「膝蓋對準第二根腳趾，落地時膝蓋往外推一點」".into(), risk: MisuseRisk::Low, safety: true }),
            practice: Some(Advice { text_zh: "對鏡做弓步落地 10 次 × 3 組，膝蓋貼一條彈力帶往內拉、你往外撐；側躺抬腿 15 次 × 3 組".into(), risk: MisuseRisk::Low, safety: true }),
            target_zh: Some(format!("每次跨步內扣都小於 {VALGUS_DEG:.0}°")),
            clips: bad.iter().take(5).map(|l| ClipRef { t_us: l.t_us, note_zh: Some(format!("{}，{:.0}°", side(l), l.valgus_deg)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: bad.len() as u32, n_seen: n_l, p0: 0.0 }, n_unseen: 0, is_risk: true },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 0,
        });
    }
    if !stiff.is_empty() {
        findings.push(Finding {
            id: "landing:stiff".into(),
            kind: FindingKind::Risk,
            title_zh: "跨步落地時膝蓋太直（落地太硬）".into(),
            situation_zh: format!("跨步落地後 0.15 秒內（共 {n_l} 次跨步）"),
            metrics: vec![MetricLine { label_zh: "落地屈膝角最大".into(), value_zh: format!("{:.0}°（{}/{n_l} 次超過 {STIFF_DEG:.0}°）", stiff.iter().map(|l| l.knee_flex_deg).fold(0.0, f64::max), stiff.len()), band_zh: Some("暫定".into()) }],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec!["膝蓋打直落地，衝擊直接傳到關節".into()],
            cue: Some(Advice { text_zh: "「腳跟先著地，膝蓋順勢彎」".into(), risk: MisuseRisk::Low, safety: true }),
            practice: Some(Advice { text_zh: "弓步落地聽聲音：越安靜越好，10 次 × 3 組".into(), risk: MisuseRisk::Low, safety: true }),
            target_zh: Some(format!("落地屈膝角都小於 {STIFF_DEG:.0}°")),
            clips: stiff.iter().take(4).map(|l| ClipRef { t_us: l.t_us, note_zh: Some(format!("{:.0}°", l.knee_flex_deg)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: stiff.len() as u32, n_seen: n_l, p0: 0.0 }, n_unseen: 0, is_risk: true },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 0,
        });
    }
    if kot.len() >= 2 {
        findings.push(Finding {
            id: "landing:knee_over_toe".into(),
            kind: FindingKind::BadHabit,
            title_zh: "跨步時膝蓋超過腳尖太多".into(),
            situation_zh: format!("跨步落地（共 {n_l} 次）"),
            metrics: vec![MetricLine { label_zh: "膝蓋在腳尖前".into(), value_zh: format!("最多 {:.0} cm（{}/{n_l} 次超過 {:.0} cm）", kot.iter().map(|l| l.knee_over_toe_m).fold(0.0, f64::max) * 100.0, kot.len(), KNEE_OVER_TOE_M * 100.0), band_zh: Some("暫定".into()) }],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: vec!["跨步太短、重心太前，膝蓋負擔變大".into()],
            cue: Some(Advice { text_zh: "「跨大一點，小腿接近垂直地面」".into(), risk: MisuseRisk::Medium, safety: false }),
            practice: Some(Advice { text_zh: "地上貼膠帶標出跨步距離，弓步 10 次 × 3 組".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some(format!("膝蓋在腳尖前不超過 {:.0} cm", KNEE_OVER_TOE_M * 100.0)),
            clips: kot.iter().take(4).map(|l| ClipRef { t_us: l.t_us, note_zh: Some(format!("{:.0} cm", l.knee_over_toe_m * 100.0)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: kot.len() as u32, n_seen: n_l, p0: 0.2 }, n_unseen: 0, is_risk: false },
            decision: None,
            stage: Stage::Deep,
            producer: String::new(),
            upstream_rank: 1,
        });
    }
    write_json(&job.out("findings.json"), &findings)?;
    let detail: Vec<serde_json::Value> = landings
        .iter()
        .map(|l| serde_json::json!({ "t_us": l.t_us, "lead": if l.lead_right { "right" } else { "left" }, "valgus_deg": l.valgus_deg, "knee_flex_deg": l.knee_flex_deg, "knee_over_toe_m": l.knee_over_toe_m }))
        .collect();
    write_json(&job.out("landings.json"), &detail)?;
    let flex_mean = if landings.is_empty() { f64::NAN } else { landings.iter().map(|l| l.knee_flex_deg).sum::<f64>() / landings.len() as f64 };
    let mut res = PluginResult::ok()
        .message(format!("找到 {n_l} 次跨步落地；膝內扣超過 {VALGUS_DEG:.0}° 的 {} 次、落地太直的 {} 次", bad.len(), stiff.len()))
        .metric("landing.n_lunges", n_l as f64)
        .metric("landing.valgus_events", bad.len() as f64)
        .metric("landing.valgus_max_deg", landings.iter().map(|l| l.valgus_deg).fold(f64::NEG_INFINITY, f64::max))
        .metric("landing.knee_flex_deg_mean", flex_mean);
    res.findings_file = Some("findings.json".into());
    Ok(res)
}
