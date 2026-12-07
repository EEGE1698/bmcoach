//! 外掛：步法（分腿墊步、墊步時機、第一步啟動）。
//!
//! 門檻都是暫定值（標在報告裡），等預載基準庫建好後換成範本帶。

use bm_core::evidence::{Claim, Evidence, MisuseRisk};
use bm_core::files::{CourtMapFile, FirstStepRec, FirstStepsFile, ReceivesFile, SplitStepRec, SplitStepsFile};
use bm_core::finding::{Advice, ClipRef, Finding, FindingKind, MetricLine, Stage};
use bm_core::obs::{Coverage, Obs, SeenStats};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::posestore::PoseStore;
use bm_core::signal::kinds;
use bm_core::files::{FirstStepInfo, SplitStepInfo};
use bm_core::pose3d::Pose3Store;
use bm_core::skeleton::Joint;
use bm_kin::footwork::{first_step_after, split_step, FirstStepParams, SplitStepParams};
use bm_kin::View;

const P0_SPLIT: f64 = 0.2;
const SPLIT_TARGET: f64 = 0.8;
const LATE_S: f64 = 0.25;
const P0_LATE: f64 = 0.2;
const TIMING_BAND: (f64, f64) = (-0.10, 0.12);

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let rec: ReceivesFile = read_json(&job.require_path(kinds::RECEIVES)?)?;
    let store = PoseStore::read_from(&job.require_path(kinds::POSE2D)?).map_err(|e| format!("讀骨架檔失敗：{e}"))?;
    let cmap: Option<CourtMapFile> = job.input_path(kinds::COURT_MAP).map(|p| read_json(&p)).transpose()?;
    let v = View::new(&store, rec.me, 0.3).ok_or(format!("骨架資料裡找不到編號 {}", rec.me))?;
    // 有 3D 骨架時，墊步直接看雙腳踝離地高度（不受前後移動影響）
    let p3: Option<Pose3Store> = job.input_path(kinds::POSE3D).map(|p| Pose3Store::read_from(&p)).transpose().map_err(|e| format!("讀 3D 骨架失敗：{e}"))?;
    let floor3 = p3.as_ref().and_then(|p| p.track(rec.me)).map(|t| {
        let mut zs: Vec<Vec<f64>> = vec![Vec::new(), Vec::new()];
        for f in 0..t.data.len() / (bm_core::skeleton::JOINT_COUNT * 4) {
            for (k, j) in [Joint::LeftAnkle, Joint::RightAnkle].iter().enumerate() {
                if let Some(p) = t.joint(f, *j).seen() {
                    zs[k].push(p[2]);
                }
            }
        }
        let pct = |v: &mut Vec<f64>| -> f64 {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            v.get(v.len() / 20).copied().unwrap_or(0.08)
        };
        [pct(&mut zs[0]), pct(&mut zs[1])]
    });
    let h = cmap.as_ref().map(|c| c.h_image_to_court);
    let (fp, sp) = (FirstStepParams::default(), SplitStepParams::default());
    let mut firsts = Vec::new();
    let mut splits = Vec::new();
    let mut n3 = 0usize;
    for r in &rec.receives {
        // 先找墊步（看腳有沒有一起離地又落回），再從落地之後找第一步：
        // 腳在空中時，地面換算的位置會往遠處偏，先找第一步會把墊步誤判成「已經出發」
        let split = match (&p3, floor3) {
            (Some(p), Some(fl)) => split3d(p, rec.me, r.opp_hit_t, fl).unwrap_or_else(|| split_step(&v, r.opp_hit_t, None, &sp)),
            _ => split_step(&v, r.opp_hit_t, None, &sp),
        };
        let info = split.get().flatten();
        // 有 3D 骨架時第一步看水平位移（不受離地影響）；這一球沒有 3D 資料才用 2D
        let first = match p3.as_ref().and_then(|p| first3d(p, rec.me, r.opp_hit_t, info.as_ref(), &fp)) {
            Some(f) => {
                n3 += 1;
                f
            }
            None => first_step_after(&v, r.opp_hit_t, h.as_ref(), &fp, info.as_ref()),
        };
        firsts.push(FirstStepRec { idx: r.idx, opp_hit_t: r.opp_hit_t, my_hit_t: r.my_hit_t, first });
        splits.push(SplitStepRec { idx: r.idx, opp_hit_t: r.opp_hit_t, my_hit_t: r.my_hit_t, split });
    }
    write_json(&job.out("split_steps.json"), &SplitStepsFile { me: rec.me, items: splits.clone() })?;
    write_json(&job.out("first_steps.json"), &FirstStepsFile { me: rec.me, items: firsts.clone() })?;
    let findings = build(&splits, &firsts, h.is_some());
    write_json(&job.out("findings.json"), &findings)?;

    let n = splits.len().max(1) as f64;
    let cov_s = splits.iter().filter(|s| s.split.is_seen()).count() as f64 / n;
    let cov_f = firsts.iter().filter(|f| f.first.is_seen()).count() as f64 / n;
    let mut res = PluginResult::ok()
        .produce(kinds::SPLIT_STEPS, "split_steps.json", 0.7, cov_s, splits.len() as u64)
        .produce(kinds::FIRST_STEPS, "first_steps.json", if h.is_some() { 0.8 } else { 0.6 }, cov_f, firsts.len() as u64)
        .message(format!("{} 次接球；墊步看得到 {:.0}%、第一步看得到 {:.0}%", splits.len(), cov_s * 100.0, cov_f * 100.0));
    // 關鍵數字（範本比對、長期追蹤用）：只算看得到的
    let seen_splits: Vec<&SplitStepRec> = splits.iter().filter(|s| s.split.is_seen()).collect();
    if !seen_splits.is_empty() {
        let infos: Vec<SplitStepInfo> = seen_splits.iter().filter_map(|s| s.split.get().flatten()).collect();
        res = res.metric("footwork.split_rate", infos.len() as f64 / seen_splits.len() as f64);
        if !infos.is_empty() {
            res = res.metric("footwork.split_land_s", infos.iter().map(|i| i.landing_rel_s).sum::<f64>() / infos.len() as f64);
        }
    }
    let delays: Vec<f64> = firsts.iter().filter_map(|f| f.first.get().flatten()).map(|i| i.delay_s).collect();
    if !delays.is_empty() {
        res = res.metric("footwork.first_step_s", delays.iter().sum::<f64>() / delays.len() as f64);
    }
    if n3 > 0 {
        res = res.message(format!("{n3} 次接球的第一步用 3D 水平位移判斷"));
    } else if h.is_none() {
        res = res.message("沒有球場標定，第一步改用畫面像素 ÷ 身高判斷（較不準）");
    }
    res.findings_file = Some("findings.json".into());
    Ok(res)
}

/// 3D 第一步：雙腳踝中點的水平位移（公尺），離地不影響。看不到就回傳 None（改用 2D）。
fn first3d(p: &Pose3Store, me: u32, t_ref: i64, split: Option<&SplitStepInfo>, fp: &FirstStepParams) -> Option<Obs<Option<FirstStepInfo>>> {
    use bm_signal::filter::filtfilt_obs_t;
    let tr = p.track(me)?;
    let r = p.frames_between(t_ref + (fp.ref_from_s * 1e6) as i64, t_ref + (fp.horizon_s * 1e6) as i64);
    if r.len() < 8 {
        return None;
    }
    let times: Vec<i64> = r.clone().map(|f| p.times_us[f]).collect();
    let mid: Vec<Option<[f64; 2]>> = r
        .clone()
        .map(|f| match (tr.joint(f, Joint::LeftAnkle).seen(), tr.joint(f, Joint::RightAnkle).seen()) {
            (Some(a), Some(b)) => Some([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]),
            _ => None,
        })
        .collect();
    if (mid.iter().filter(|m| m.is_some()).count() as f64) < fp.min_visible * mid.len() as f64 {
        return None;
    }
    let comp = |k: usize| -> Vec<Obs<f64>> { mid.iter().map(|m| m.map(|q| Obs::Seen(q[k])).unwrap_or(Obs::Unseen(bm_core::obs::Unseen::Occluded))).collect() };
    let xs = filtfilt_obs_t(&times, &comp(0), fp.smooth_hz, 7);
    let ys = filtfilt_obs_t(&times, &comp(1), fp.smooth_hz, 7);
    let mut r1 = t_ref + (fp.ref_to_s * 1e6) as i64;
    if let Some(sp) = split {
        r1 = r1.min(sp.takeoff_t - 30_000);
    }
    let r0 = t_ref + (fp.ref_from_s * 1e6) as i64;
    let pick = |a: i64, b: i64| -> (Vec<f64>, Vec<f64>) {
        let mut rx = Vec::new();
        let mut ry = Vec::new();
        for k in 0..times.len() {
            if times[k] >= a && times[k] <= b {
                if let (Some(x), Some(y)) = (xs[k].get(), ys[k].get()) {
                    rx.push(x);
                    ry.push(y);
                }
            }
        }
        (rx, ry)
    };
    let (mut rx, mut ry) = pick(r0, r1);
    if rx.len() < 3 {
        if let Some(sp) = split {
            (rx, ry) = pick(sp.landing_t + 20_000, sp.landing_t + 100_000);
        }
    }
    if rx.len() < 3 {
        return None;
    }
    let ref_pts: Vec<[f64; 2]> = rx.iter().zip(&ry).map(|(x, y)| [*x, *y]).collect();
    let refp = [bm_core::math::median(&mut rx)?, bm_core::math::median(&mut ry)?];
    let spread = ref_pts.iter().map(|q| ((q[0] - refp[0]).powi(2) + (q[1] - refp[1]).powi(2)).sqrt()).fold(0.0, f64::max);
    if spread > 3.0 * fp.start_thr_m {
        return Some(Obs::Unseen(bm_core::obs::Unseen::Inconsistent));
    }
    let disp: Vec<Option<f64>> = (0..times.len()).map(|k| xs[k].get().zip(ys[k].get()).map(|(x, y)| ((x - refp[0]).powi(2) + (y - refp[1]).powi(2)).sqrt())).collect();
    let floor_t = split.map(|sp| sp.landing_t).unwrap_or(i64::MIN);
    let t_search = (t_ref + (fp.search_from_s * 1e6) as i64).max(floor_t);
    let sustain = (fp.sustain_s * 1e6) as i64;
    for k in 0..times.len() {
        if times[k] < t_search || times.last().is_some_and(|&tl| tl - times[k] < sustain) {
            continue;
        }
        let mut cnt = 0;
        let ok = (k..times.len()).take_while(|&d| times[d] - times[k] <= sustain).all(|d| {
            let above = disp[d].is_some_and(|x| x > fp.move_thr_m);
            cnt += above as usize;
            above
        });
        if ok && cnt >= 2 {
            let mut j = k;
            while j > 0 && times[j - 1] >= floor_t && disp[j - 1].is_some_and(|x| x > fp.start_thr_m) {
                j -= 1;
            }
            let start_t = times[j];
            return Some(Obs::Seen(Some(FirstStepInfo { start_t, delay_s: (start_t - t_ref) as f64 / 1e6, court_units: true })));
        }
    }
    if times.last().is_some_and(|&te| te < t_ref + (fp.horizon_s * 1e6) as i64 - 100_000) {
        return Some(Obs::Unseen(bm_core::obs::Unseen::NoData));
    }
    Some(Obs::Seen(None))
}

/// 3D 墊步：對手擊球前 0.45 秒到後 0.20 秒內，雙腳踝同時離地 3 cm 以上、持續 40–300 毫秒。
fn split3d(p: &Pose3Store, me: u32, t_opp: i64, floor: [f64; 2]) -> Option<Obs<Option<SplitStepInfo>>> {
    let tr = p.track(me)?;
    let r = p.frames_between(t_opp - 450_000, t_opp + 200_000);
    if r.is_empty() {
        return None;
    }
    let mut seen = 0usize;
    let mut best: Option<(usize, usize, f64)> = None;
    let mut run: Option<(usize, f64)> = None;
    for f in r.clone() {
        let (l, rr) = (tr.joint(f, Joint::LeftAnkle).seen().copied(), tr.joint(f, Joint::RightAnkle).seen().copied());
        let up = match (l, rr) {
            (Some(a), Some(b)) => {
                seen += 1;
                let h = (a[2] - floor[0]).min(b[2] - floor[1]);
                (h > 0.03).then_some(h)
            }
            _ => None,
        };
        match (up, run) {
            (Some(h), None) => run = Some((f, h)),
            (Some(h), Some((s, m))) => run = Some((s, m.max(h))),
            (None, Some((s, m))) => {
                if best.map_or(true, |b| f - s > b.1 - b.0) {
                    best = Some((s, f, m));
                }
                run = None;
            }
            (None, None) => {}
        }
    }
    if let Some((s, m)) = run {
        let e = r.end;
        if best.map_or(true, |b| e - s > b.1 - b.0) {
            best = Some((s, e, m));
        }
    }
    if (seen as f64) < 0.7 * r.len() as f64 {
        return Some(Obs::Unseen(bm_core::obs::Unseen::Occluded));
    }
    Some(Obs::Seen(best.and_then(|(s, e, m)| {
        let (t0, t1) = (p.times_us[s], p.times_us[e.min(p.n_frames() - 1)]);
        let dur = (t1 - t0) as f64 / 1e6;
        (0.04..=0.30).contains(&dur).then(|| SplitStepInfo { takeoff_t: t0, landing_t: t1, landing_rel_s: (t1 - t_opp) as f64 / 1e6, amp_body: m / 1.75 })
    })))
}

fn fmt_s(x: f64) -> String {
    format!("{}{:.2} s", if x >= 0.0 { "+" } else { "−" }, x.abs())
}

fn build(splits: &[SplitStepRec], firsts: &[FirstStepRec], court: bool) -> Vec<Finding> {
    let mut out = Vec::new();
    let split_obs: Vec<Obs<bool>> = splits.iter().map(|s| s.split.map(|o| o.is_some())).collect();
    let cov = Coverage::from_obs(split_obs.iter());
    let timings: Vec<Obs<f64>> =
        splits.iter().filter_map(|s| if let Obs::Seen(Some(i)) = s.split { Some(Obs::Seen(i.landing_rel_s)) } else { None }).collect();
    let ts = SeenStats::of(timings.iter());

    let delays: Vec<(i64, f64)> =
        firsts.iter().filter_map(|f| if let Obs::Seen(Some(i)) = f.first { Some((f.opp_hit_t, i.delay_s)) } else { None }).collect();
    let fs_unseen = firsts.iter().filter(|f| !f.first.is_seen()).count() as u32;
    let k_late = delays.iter().filter(|d| d.1 > LATE_S).count() as u32;
    let n_d = delays.len() as u32;
    let split_problem = cov.seen() > 0 && cov.no > 0 && (cov.no as f64 / cov.seen() as f64) > P0_SPLIT;
    let late_problem = n_d > 0 && k_late > 0 && (k_late as f64 / n_d as f64) > P0_LATE;

    if split_problem {
        let mut metrics = Vec::new();
        if ts.has_data() {
            metrics.push(MetricLine {
                label_zh: "有墊步時的落地時機（相對對手擊球）".into(),
                value_zh: format!("{} ±{:.2}（{} 次）", fmt_s(ts.mean), ts.sd, ts.n_seen),
                band_zh: Some(format!("暫定 {}～{}", fmt_s(TIMING_BAND.0), fmt_s(TIMING_BAND.1))),
            });
        }
        let mut causes = vec!["墊步晚了，第一步就晚，到位與擊球點跟著晚（墊步 → 第一步 → 到位 → 擊球點）".to_string()];
        if late_problem {
            causes.push("後果：第一步偏晚（見「第一步啟動偏晚」）".into());
        }
        out.push(Finding {
            id: "footwork:split_step_rate".into(),
            kind: FindingKind::BadHabit,
            title_zh: "對手出手時常沒有分腿墊步".into(),
            situation_zh: format!("對手擊球、你準備接球（共 {} 次）", cov.total()),
            metrics,
            coverage: Some(cov),
            coverage_label_zh: Some("墊步".into()),
            causes_zh: causes,
            cue: Some(Advice { text_zh: "「對手拍子往前揮時你離地，球離拍時你落地」".into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice {
                text_zh: "隨機餵網前與後場，只要求每球都有墊步；3 組 × 20 球，錄後方高位".into(),
                risk: MisuseRisk::Low,
                safety: false,
            }),
            target_zh: Some(format!("每 10 球至少 {:.0} 球有墊步（暫定目標）", SPLIT_TARGET * 10.0)),
            clips: splits
                .iter()
                .filter(|s| s.split == Obs::Seen(None))
                .take(5)
                .map(|s| ClipRef { t_us: s.opp_hit_t, note_zh: Some("沒有墊步".into()) })
                .collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: cov.no, n_seen: cov.seen(), p0: P0_SPLIT }, n_unseen: cov.unseen, is_risk: false },
            decision: None,
            stage: Stage::Initial,
            producer: String::new(),
            upstream_rank: 0,
        });
    } else if cov.seen() >= 8 && cov.rate_yes().unwrap_or(0.0) >= SPLIT_TARGET {
        out.push(Finding {
            id: "footwork:split_step_strength".into(),
            kind: FindingKind::Strength,
            title_zh: "墊步很穩定，要保留".into(),
            situation_zh: format!("對手擊球、你準備接球（共 {} 次）", cov.total()),
            metrics: vec![],
            coverage: Some(cov),
            coverage_label_zh: Some("墊步".into()),
            causes_zh: vec!["這是步法的起點，其他調整不要破壞它".into()],
            cue: Some(Advice { text_zh: "「照現在的節奏」".into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice { text_zh: "熱身時保留 20 次墊步啟動".into(), risk: MisuseRisk::Low, safety: false }),
            target_zh: Some("維持 ≥80%".into()),
            clips: splits
                .iter()
                .filter(|s| matches!(s.split, Obs::Seen(Some(_))))
                .take(3)
                .map(|s| ClipRef { t_us: s.opp_hit_t, note_zh: Some("好的墊步".into()) })
                .collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: cov.yes, n_seen: cov.seen(), p0: 0.6 }, n_unseen: cov.unseen, is_risk: false },
            decision: None,
            stage: Stage::Initial,
            producer: String::new(),
            upstream_rank: 0,
        });
    }

    if ts.has_data() {
        let (lo, hi) = TIMING_BAND;
        // 方向、要不要報、標題、片段都看同一個數字：中位數（少數離群值拉不動，不會出現「標題說太晚、平均卻是太早」）
        let mut vals: Vec<f64> = timings.iter().filter_map(|t| t.get()).collect();
        let med = bm_core::math::median(&mut vals).unwrap_or(ts.mean);
        let late = |x: f64| x > hi;
        let early = |x: f64| x < lo;
        let (side, edge, on_side): (&str, f64, &dyn Fn(f64) -> bool) = if med > hi { ("太晚", hi, &late) } else { ("太早", lo, &early) };
        let k = timings.iter().filter(|t| t.get().is_some_and(on_side)).count();
        if k > 0 && (med > hi || med < lo) {
            let effect = (med - edge).abs() / ts.se().max(0.02);
            out.push(Finding {
                id: "footwork:split_step_timing".into(),
                kind: FindingKind::BadHabit,
                title_zh: format!("墊步落地{side}"),
                situation_zh: format!("有墊步的 {} 次", ts.n_seen),
                metrics: vec![MetricLine {
                    label_zh: "落地時機（相對對手擊球）".into(),
                    value_zh: format!("中位數 {}（平均 {} ±{:.2}）", fmt_s(med), fmt_s(ts.mean), ts.sd),
                    band_zh: Some(format!("暫定 {}～{}", fmt_s(lo), fmt_s(hi))),
                }],
                coverage: None,
                coverage_label_zh: None,
                causes_zh: vec!["墊步太早會在原地等球，太晚會來不及出發".into()],
                cue: Some(Advice { text_zh: "「看對手揮拍，球離拍那一刻落地」".into(), risk: MisuseRisk::Low, safety: false }),
                practice: Some(Advice { text_zh: "對著對手揮拍節奏做墊步，20 次 × 3 組，錄側面".into(), risk: MisuseRisk::Low, safety: false }),
                target_zh: Some(format!("落地時機在 {}～{}（暫定）", fmt_s(lo), fmt_s(hi))),
                clips: splits
                    .iter()
                    .filter(|s| matches!(s.split, Obs::Seen(Some(i)) if on_side(i.landing_rel_s)))
                    .take(4)
                    .map(|s| ClipRef { t_us: s.opp_hit_t, note_zh: None })
                    .collect(),
                evidence: Evidence { claim: Claim::Consistent { k_consistent: k as u32, n_seen: ts.n_seen, effect_ratio: effect }, n_unseen: 0, is_risk: false },
                decision: None,
                stage: Stage::Initial,
                producer: String::new(),
                upstream_rank: 0,
            });
        }
    }

    if late_problem {
        let mean = delays.iter().map(|d| d.1).sum::<f64>() / n_d as f64;
        let mut causes = Vec::new();
        if split_problem {
            causes.push("可能的上游原因：沒有墊步（見「對手出手時常沒有分腿墊步」）".to_string());
            causes.push("其他可能：預判不足、站姿重心太高".to_string());
        } else {
            causes.push("可能原因：預判不足、站姿重心太高、墊步時機不對".to_string());
        }
        out.push(Finding {
            id: "footwork:first_step_late".into(),
            kind: FindingKind::Weakness,
            title_zh: "對手出手後，第一步啟動偏晚".into(),
            situation_zh: format!("對手擊球、你準備接球（看得到 {} 次）", n_d),
            metrics: vec![
                MetricLine {
                    label_zh: "第一步啟動（相對對手擊球）".into(),
                    value_zh: format!("平均 {:.2} s；偏晚 {}/{}，另 {} 球看不到", mean, k_late, n_d, fs_unseen),
                    band_zh: Some(format!("暫定 ≤{:.2} s", LATE_S)),
                },
                MetricLine {
                    label_zh: "量法".into(),
                    value_zh: if court {
                        "雙腳踝中點在球場上移動超過 3 cm 算出發（略晚於真正離地）".into()
                    } else {
                        "沒有球場標定，用畫面像素 ÷ 身高判斷（較不準）".into()
                    },
                    band_zh: None,
                },
            ],
            coverage: None,
            coverage_label_zh: None,
            causes_zh: causes,
            cue: Some(Advice { text_zh: "「看對手拍面，球一離拍就推地出發」".into(), risk: MisuseRisk::Low, safety: false }),
            practice: Some(Advice {
                text_zh: "隨機方向啟動：餵球者手指方向，0.2 秒內出第一步；20 次 × 3 組".into(),
                risk: MisuseRisk::Low,
                safety: false,
            }),
            target_zh: Some(format!("第一步 ≤{:.2} s（暫定）", LATE_S)),
            clips: delays.iter().filter(|d| d.1 > LATE_S).take(5).map(|d| ClipRef { t_us: d.0, note_zh: Some(format!("{:.2} s", d.1)) }).collect(),
            evidence: Evidence { claim: Claim::RateAbove { k_bad: k_late, n_seen: n_d, p0: P0_LATE }, n_unseen: fs_unseen, is_risk: false },
            decision: None,
            stage: Stage::Initial,
            producer: String::new(),
            upstream_rank: 1,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::pose3d::Track3;

    /// 雙腳踝在地面上，前後位置（公尺）由 `off(t)` 決定；60 fps、只錄到 `n` 幀。
    fn walker(n: usize, off: impl Fn(f64) -> f64) -> Pose3Store {
        let fps = 60.0;
        let times: Vec<i64> = (0..n).map(|i| (i as f64 / fps * 1e6) as i64).collect();
        let mut p = Pose3Store::new(fps, times);
        let mut tr = Track3::new(1, n);
        for i in 0..n {
            let x = off(i as f64 / fps);
            tr.set(i, Joint::LeftAnkle, [x, -0.1, 0.0], 1.0);
            tr.set(i, Joint::RightAnkle, [x, 0.1, 0.0], 1.0);
        }
        p.tracks.push(tr);
        p
    }

    /// 標題、數字、片段要講同一件事：多數太晚、少數極早把平均拉成「太早」時，照中位數報「太晚」，片段只放太晚的
    #[test]
    fn split_timing_title_value_and_clips_agree() {
        let rec = |i: u32, rel: f64| SplitStepRec {
            idx: i,
            opp_hit_t: 1_000_000 * (i as i64 + 1),
            my_hit_t: None,
            split: Obs::Seen(Some(SplitStepInfo { takeoff_t: 0, landing_t: 0, landing_rel_s: rel, amp_body: 0.05 })),
        };
        let splits: Vec<SplitStepRec> = (0..7).map(|i| rec(i, if i < 4 { 0.20 } else { -0.60 })).collect();
        let fs = build(&splits, &[], false);
        let f = fs.iter().find(|f| f.id == "footwork:split_step_timing").expect("要報墊步時機");
        assert!(f.title_zh.contains("太晚"), "{}", f.title_zh);
        assert!(f.metrics[0].value_zh.starts_with("中位數 +0.20"), "{}", f.metrics[0].value_zh);
        let late_t: Vec<i64> = splits[..4].iter().map(|s| s.opp_hit_t).collect();
        assert!(!f.clips.is_empty() && f.clips.iter().all(|c| late_t.contains(&c.t_us)), "片段只放太晚的那幾球");
    }

    #[test]
    fn first3d_stance_still_moving_gives_no_number() {
        // 0.3–0.9 s 還在回位（1.5 m/s），1.0 s 對手擊球，1.3 s 才真的啟動：參考位置不穩，不能給第一步的數字
        let p = walker(120, |t| (t - 0.3).clamp(0.0, 0.6) * 1.5 + (t - 1.3).clamp(0.0, 0.5) * 4.0);
        let r = first3d(&p, 1, 1_000_000, None, &FirstStepParams::default());
        assert_eq!(r, Some(Obs::Unseen(bm_core::obs::Unseen::Inconsistent)), "{r:?}");
        // 對照：回位早就走完、站穩了，同樣的啟動照常量得出來
        let ok = walker(120, |t| t.clamp(0.0, 0.2) * 1.5 + (t - 1.3).clamp(0.0, 0.5) * 4.0);
        let info = first3d(&ok, 1, 1_000_000, None, &FirstStepParams::default()).and_then(|o| o.get().flatten()).expect("站穩之後的啟動要量得出來");
        assert!(info.delay_s > 0.2 && info.delay_s < 0.4, "delay {}", info.delay_s);
    }

    #[test]
    fn first3d_data_ending_early_is_unseen_not_absent() {
        // 站著不動，錄影在對手擊球後 0.3 秒就停了：沒看到出發不等於沒有出發
        let cut = walker(78, |_| 0.0);
        assert_eq!(first3d(&cut, 1, 1_000_000, None, &FirstStepParams::default()), Some(Obs::Unseen(bm_core::obs::Unseen::NoData)));
        // 對照：看完整個觀察期都沒動，才算沒有移動
        let full = walker(120, |_| 0.0);
        assert_eq!(first3d(&full, 1, 1_000_000, None, &FirstStepParams::default()), Some(Obs::Seen(None)));
    }
}
