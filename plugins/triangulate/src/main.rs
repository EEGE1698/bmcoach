//! 外掛：3D 骨架、球、球拍重建（多機位三角化）。
//!
//! 1. 跨機位認人：同一個人在每支機位的雙腳球場位置應該一致
//! 2. 以主機位的每一幀為時間軸，其他機位依校正的時間換算後內插
//! 3. 每個關節用看得到的機位做線性三角化；重投影誤差太大就丟掉最差的機位重算，仍不行就記為看不到

use bm_core::files::{CameraCalib, HitsFile, MulticamFile, MultiviewCalibFile, Racket2dFile, Shuttle2dFile, Shuttle3dFile, Shuttle3dSegment};
use bm_core::math::{V2, V3};
use bm_core::plugin::{plugin_main, read_json, write_json, write_json_compact, Job, PluginResult};
use bm_core::pose3d::{Pose3Store, Track3};
use bm_core::posestore::{PoseStore, TrackData};
use bm_core::signal::kinds;
use bm_core::skeleton::{Joint, ALL_JOINTS};
use bm_geom::{ray_geometry, triangulate, Camera};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

const CONF: f64 = 0.3;
const MAX_ERR_PX: f64 = 12.0;
/// 有效視線夾角低於這個就不輸出：夾角 5° 時，10 公尺外 2 px 的誤差在深度方向約 15 公分
const MIN_PARALLAX_DEG: f64 = 5.0;
/// 估深度誤差用的像素誤差（骨架關鍵點的典型誤差）
const SIGMA_PX: f64 = 2.0;
/// 深度方向誤差估計超過這個（公尺）也不輸出：夾角過了門檻、但人離相機太遠時仍可能量不準
const MAX_DEPTH_SIGMA_M: f64 = 0.15;

/// 平均重投影誤差；一個點都沒成功時沒有誤差可言（不能當成 0，否則品質會算成 100%）。
fn pose3d_mean_err(n_ok: u64, err_sum: f64) -> Option<f64> {
    (n_ok > 0 && err_sum.is_finite()).then(|| (err_sum / n_ok as f64).max(0.0))
}

fn main() {
    plugin_main(run)
}

struct View {
    calib: CameraCalib,
    cam: Camera,
    store: PoseStore,
    shuttle: Option<Shuttle2dFile>,
    racket: Option<Racket2dFile>,
    /// 參考機位的人 → 這支機位的人
    ids: BTreeMap<u32, u32>,
}

impl View {
    fn h_court_to_image(&self) -> [[f64; 3]; 3] {
        let (r, t) = (&self.calib.r, &self.calib.t);
        let k = [[self.calib.f, 0.0, self.calib.cx], [0.0, self.calib.f, self.calib.cy], [0.0, 0.0, 1.0]];
        let m = [[r[0][0], r[0][1], t[0]], [r[1][0], r[1][1], t[1]], [r[2][0], r[2][1], t[2]]];
        bm_core::math::mat3_mul(&k, &m)
    }

    /// 參考時間 t_ref 時，這支機位某人某關節的 2D 位置（前後兩幀內插）。
    fn joint_at(&self, track: u32, j: Joint, t_ref: f64) -> Option<V2> {
        let tr = self.store.track(track)?;
        let tc = self.calib.from_ref(t_ref);
        interp(&self.store.times_us, tc, |f| tr.joint(f, j, CONF).seen().copied())
    }
}

fn interp(times: &[i64], tc: f64, get: impl Fn(usize) -> Option<V2>) -> Option<V2> {
    let n = times.len();
    if n < 2 {
        return None;
    }
    let i = times.partition_point(|&t| (t as f64) < tc);
    if i == 0 || i >= n {
        return None;
    }
    let (t0, t1) = (times[i - 1] as f64, times[i] as f64);
    if t1 - t0 > 60_000.0 {
        return None;
    }
    let (a, b) = (get(i - 1)?, get(i)?);
    let w = (tc - t0) / (t1 - t0);
    Some([a[0] + (b[0] - a[0]) * w, a[1] + (b[1] - a[1]) * w])
}

#[derive(Debug, PartialEq)]
enum Reject {
    /// 重投影誤差太大（機位對不起來）
    Reproj,
    /// 機位的視線幾乎平行或在同一直線上：像素看起來對，深度卻不可靠
    Geometry,
}

/// 多視角三角化，誤差太大時丟掉最差的機位重算；最後還要檢查視線夾角夠不夠量出深度。
fn robust(views: &mut Vec<(Camera, V2)>) -> Option<(V3, f64)> {
    robust_checked(views).ok().map(|(p, e, _)| (p, e))
}

/// 成功時回傳（點、重投影誤差 px、深度方向誤差估計 m）
fn robust_checked(views: &mut Vec<(Camera, V2)>) -> Result<(V3, f64, f64), Reject> {
    while views.len() >= 2 {
        let (p, err) = triangulate(views).map_err(|_| Reject::Reproj)?;
        if err <= MAX_ERR_PX {
            let g = ray_geometry(views, p, SIGMA_PX);
            return if g.parallax_deg >= MIN_PARALLAX_DEG && g.depth_sigma_m <= MAX_DEPTH_SIGMA_M { Ok((p, err, g.depth_sigma_m)) } else { Err(Reject::Geometry) };
        }
        if views.len() == 2 {
            return Err(Reject::Reproj);
        }
        let worst = views
            .iter()
            .enumerate()
            .map(|(i, (c, q))| (i, c.project(p).get().map(|r| ((r[0] - q[0]).powi(2) + (r[1] - q[1]).powi(2)).sqrt()).unwrap_or(f64::INFINITY)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .ok_or(Reject::Reproj)?
            .0;
        views.remove(worst);
    }
    Err(Reject::Reproj)
}

fn feet(tr: &TrackData, f: usize) -> Option<V2> {
    let l = tr.joint(f, Joint::LeftAnkle, CONF).seen().copied();
    let r = tr.joint(f, Joint::RightAnkle, CONF).seen().copied();
    match (l, r) {
        (Some(a), Some(b)) => Some([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]),
        (Some(a), None) | (None, Some(a)) => Some(a),
        _ => None,
    }
}

fn apply_h(h: &[[f64; 3]; 3], p: V2) -> Option<V2> {
    bm_core::math::apply_h(h, p)
}

/// 參考機位的每個人，找出其他機位裡雙腳球場位置最一致的那個人。
fn match_ids(refv: &View, v: &View) -> BTreeMap<u32, u32> {
    let h_ref = bm_core::math::mat3_inv(&refv.h_court_to_image());
    let h_v = bm_core::math::mat3_inv(&v.h_court_to_image());
    let (Some(h_ref), Some(h_v)) = (h_ref, h_v) else { return BTreeMap::new() };
    let mut cost: Vec<(f64, u32, u32)> = Vec::new();
    let step = ((refv.store.fps / 10.0).round() as usize).max(1);
    for a in &refv.store.tracks {
        for b in &v.store.tracks {
            let mut ds = Vec::new();
            for f in (0..refv.store.n_frames()).step_by(step) {
                let Some(pa) = feet(a, f).and_then(|p| apply_h(&h_ref, p)) else { continue };
                let t_ref = refv.store.times_us[f] as f64;
                let tc = v.calib.from_ref(t_ref);
                let Some(pb) = interp(&v.store.times_us, tc, |g| feet(b, g)).and_then(|p| apply_h(&h_v, p)) else { continue };
                ds.push(((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2)).sqrt());
            }
            if ds.len() >= 10 {
                cost.push((bm_core::math::median(&mut ds).unwrap_or(f64::INFINITY), a.id, b.id));
            }
        }
    }
    cost.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = BTreeMap::new();
    for (c, a, b) in cost {
        if c < 1.0 && !out.contains_key(&a) && !out.values().any(|x| *x == b) {
            out.insert(a, b);
        }
    }
    out
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let mc: MulticamFile = read_json(&job.require_path(kinds::MULTICAM)?)?;
    let cal: MultiviewCalibFile = read_json(&job.require_path(kinds::MULTIVIEW_CALIB)?)?;
    let mut views = Vec::new();
    for c in &cal.cameras {
        let e = mc.cameras.iter().find(|e| e.camera_id == c.camera_id).ok_or(format!("校正裡的機位 {} 不在機位清單", c.camera_id + 1))?;
        let store = PoseStore::read_from(Path::new(&e.pose2d)).map_err(|err| format!("讀機位 {} 骨架失敗：{err}", c.camera_id + 1))?;
        let shuttle = e.shuttle2d.as_ref().map(|p| read_json::<Shuttle2dFile>(Path::new(p))).transpose()?;
        let racket = e.racket2d.as_ref().map(|p| read_json::<Racket2dFile>(Path::new(p))).transpose()?;
        let cam = Camera { f: c.f, cx: c.cx, cy: c.cy, r: c.r, t: c.t };
        views.push(View { calib: c.clone(), cam, store, shuttle, racket, ids: BTreeMap::new() });
    }
    if views.len() < 2 {
        return Err("至少要兩支校正好的機位".into());
    }
    let refv_ids: Vec<u32> = views[0].store.tracks.iter().map(|t| t.id).collect();
    views[0].ids = refv_ids.iter().map(|i| (*i, *i)).collect();
    for k in 1..views.len() {
        let m = match_ids(&views[0], &views[k]);
        views[k].ids = m;
    }
    let matched: Vec<String> = (1..views.len()).map(|k| format!("機位 {} 認出 {} 人", views[k].calib.camera_id + 1, views[k].ids.len())).collect();

    // ── 骨架 ──
    let times = views[0].store.times_us.clone();
    let mut p3 = Pose3Store::new(views[0].store.fps, times.clone());
    let (mut n_ok, mut n_try, mut err_sum, mut n_geom, mut depth_sum) = (0u64, 0u64, 0.0f64, 0u64, 0.0f64);
    for &gid in &refv_ids {
        let mut tr = Track3::new(gid, times.len());
        for (f, &t) in times.iter().enumerate() {
            for j in ALL_JOINTS {
                let mut obs: Vec<(Camera, V2)> = Vec::new();
                for v in &views {
                    if let Some(&lid) = v.ids.get(&gid) {
                        if let Some(q) = v.joint_at(lid, j, t as f64) {
                            obs.push((v.cam, q));
                        }
                    }
                }
                if obs.len() < 2 {
                    continue;
                }
                n_try += 1;
                match robust_checked(&mut obs) {
                    Ok((p, e, ds)) => {
                        tr.set(f, j, p, e);
                        n_ok += 1;
                        err_sum += e;
                        depth_sum += ds;
                    }
                    Err(Reject::Geometry) => n_geom += 1,
                    Err(Reject::Reproj) => {}
                }
            }
        }
        p3.tracks.push(tr);
    }
    let mean_err = pose3d_mean_err(n_ok, err_sum).ok_or_else(|| {
        format!(
            "{}；沒有任何一個關節點能三角化（試了 {n_try} 個點，{n_geom} 個因為機位視線夾角小於 {MIN_PARALLAX_DEG:.0}°、深度不可靠；其他超過重投影門檻或只有一支機位看得到）。請確認多機位校正與時間對齊，機位最好從不同方向拍",
            matched.join("、")
        )
    })?;
    p3.write_to(&job.out("pose3d.bmp3")).map_err(|e| format!("寫 3D 骨架失敗：{e}"))?;
    let total = (times.len() * refv_ids.len() * ALL_JOINTS.len()).max(1) as f64;
    // 品質同時看像素對不對得上、深度方向準不準（深度誤差 10 公分時打七折左右）
    let mean_depth = depth_sum / n_ok.max(1) as f64;
    let quality = (1.0 / (1.0 + mean_err / 4.0)) * (1.0 / (1.0 + mean_depth / 0.25));
    let mut res = PluginResult::ok().produce(kinds::POSE3D, "pose3d.bmp3", quality.clamp(0.0, 1.0), n_ok as f64 / total, n_ok);
    res = res.message(format!(
        "{}；3D 骨架：{} 個關節點成功（{:.0}% 的可三角化點），平均重投影誤差 {:.1} px、深度方向約 ±{:.0} 公分",
        matched.join("、"),
        n_ok,
        100.0 * n_ok as f64 / n_try.max(1) as f64,
        mean_err,
        mean_depth * 100.0
    ));
    if n_geom > 0 {
        res = res.message(format!(
            "{n_geom} 個關節點因為機位視線夾角小於 {MIN_PARALLAX_DEG:.0}° 或深度方向誤差超過 {:.0} 公分而不輸出：像素對得上不代表深度準，機位要從不同方向拍",
            MAX_DEPTH_SIGMA_M * 100.0
        ));
    }

    // ── 球 ──
    let hit_times: Vec<i64> = job.input_path(kinds::HITS).map(|p| read_json::<HitsFile>(&p)).transpose()?.map(|h| h.hits.iter().map(|x| x.t_us).collect()).unwrap_or_default();
    if let Some(sref) = &views[0].shuttle {
        let mut pts: Vec<(i64, V3)> = Vec::new();
        for (i, &t) in sref.t_us.iter().enumerate() {
            let mut obs = vec![(views[0].cam, sref.px[i])];
            for v in views.iter().skip(1) {
                let Some(s) = &v.shuttle else { continue };
                let tc = v.calib.from_ref(t as f64);
                if let Some(q) = interp(&s.t_us, tc, |g| Some(s.px[g])) {
                    obs.push((v.cam, q));
                }
            }
            if obs.len() >= 2 {
                if let Some((p, _)) = robust(&mut obs) {
                    if p[2] > -0.2 && p[2] < 12.0 {
                        pts.push((t, p));
                    }
                }
            }
        }
        // 分段：有擊球時間就在擊球處切；否則看中斷（> 150 ms）或水平速度反轉
        let mut segs: Vec<Shuttle3dSegment> = Vec::new();
        let mut cur = Shuttle3dSegment { t_us: vec![], xyz: vec![] };
        for (i, (t, p)) in pts.iter().enumerate() {
            let split = if let (Some(&lt), Some(lp)) = (cur.t_us.last(), cur.xyz.last()) {
                let gap = t - lt > 150_000;
                let hit_between = hit_times.iter().any(|h| *h > lt && *h <= *t);
                let turn = if hit_times.is_empty() && cur.xyz.len() >= 2 && i + 1 < pts.len() {
                    let pp = cur.xyz[cur.xyz.len() - 2];
                    let v1 = [lp[0] - pp[0], lp[1] - pp[1]];
                    let v2 = [p[0] - lp[0], p[1] - lp[1]];
                    v1[0] * v2[0] + v1[1] * v2[1] < 0.0
                } else {
                    false
                };
                gap || turn || hit_between
            } else {
                false
            };
            if split {
                if cur.t_us.len() >= 6 {
                    segs.push(cur);
                }
                cur = Shuttle3dSegment { t_us: vec![], xyz: vec![] };
            }
            cur.t_us.push(*t);
            cur.xyz.push(*p);
        }
        if cur.t_us.len() >= 6 {
            segs.push(cur);
        }
        let n = segs.len() as u64;
        if n > 0 {
            write_json(&job.out("shuttle3d.json"), &Shuttle3dFile { segments: segs })?;
            res = res.produce(kinds::SHUTTLE3D, "shuttle3d.json", 0.8, pts.len() as f64 / sref.t_us.len().max(1) as f64, n).message(format!("球的 3D 軌跡 {n} 段（{} 個點）", pts.len()));
        }
    }

    // ── 球拍 ──
    if views[0].racket.is_some() {
        let mut frames = Vec::new();
        let rref = views[0].racket.as_ref().map(|r| r.frames.clone()).unwrap_or_default();
        // 每支機位、每個人的球拍幀先分好（依時間排序）
        let per: Vec<BTreeMap<u32, (Vec<i64>, Vec<bm_core::files::RacketFrame>)>> = views
            .iter()
            .map(|v| {
                let mut m: BTreeMap<u32, (Vec<i64>, Vec<bm_core::files::RacketFrame>)> = BTreeMap::new();
                if let Some(r) = &v.racket {
                    for f in &r.frames {
                        let e = m.entry(f.track).or_default();
                        e.0.push(f.t_us);
                        e.1.push(f.clone());
                    }
                }
                m
            })
            .collect();
        for rf in &rref {
            let mut pts3: Vec<Option<V3>> = Vec::new();
            let mut ok = 0;
            for pi in 0..5 {
                let mut obs: Vec<(Camera, V2)> = Vec::new();
                if rf.pts[pi][2] > 0.3 {
                    obs.push((views[0].cam, [rf.pts[pi][0], rf.pts[pi][1]]));
                }
                for (k, v) in views.iter().enumerate().skip(1) {
                    let Some(&lid) = v.ids.get(&rf.track) else { continue };
                    let Some((ts, mine)) = per[k].get(&lid) else { continue };
                    let tc = v.calib.from_ref(rf.t_us as f64);
                    if let Some(q) = interp(ts, tc, |g| if mine[g].pts[pi][2] > 0.3 { Some([mine[g].pts[pi][0], mine[g].pts[pi][1]]) } else { None }) {
                        obs.push((v.cam, q));
                    }
                }
                let p = if obs.len() >= 2 { robust(&mut obs).map(|x| x.0) } else { None };
                if p.is_some() {
                    ok += 1;
                }
                pts3.push(p);
            }
            if ok >= 3 {
                frames.push(json!({ "t_us": rf.t_us, "track": rf.track, "pts": pts3 }));
            }
        }
        if !frames.is_empty() {
            let n = frames.len() as u64;
            write_json_compact(&job.out("racket3d.json"), &json!({ "frames": frames }))?;
            res = res.produce("racket3d", "racket3d.json", 0.7, 1.0, n).message(format!("球拍 3D：{n} 幀"));
        }
    }
    Ok(res.metric("pose3d.mean_reproj_px", mean_err))
}

#[cfg(test)]
mod quality_tests {
    use super::pose3d_mean_err;

    #[test]
    fn side_by_side_cameras_are_rejected_for_geometry_not_pixels() {
        use super::{robust_checked, Camera, Reject};
        let target = [0.0, 0.0, 1.0];
        let a = Camera::look_at([0.0, -10.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let b = Camera::look_at([0.3, -10.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let pa = a.project(target).get().unwrap();
        let pb = b.project(target).get().unwrap();
        assert_eq!(robust_checked(&mut vec![(a, pa), (b, pb)]), Err(Reject::Geometry), "並排的兩支機位量不出深度");
        let c = Camera::look_at([10.0, 0.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let pc = c.project(target).get().unwrap();
        assert!(robust_checked(&mut vec![(a, pa), (c, pc)]).is_ok_and(|(_, _, ds)| ds < 0.05), "從不同方向拍就可以，深度誤差也小");
        // 夾角剛過門檻、但離得很遠：深度誤差太大，一樣不輸出
        let far = [0.0, 60.0, 1.0];
        let d1 = Camera::look_at([0.0, -10.0, 1.5], far, 1500.0, 1920, 1080).unwrap();
        let d2 = Camera::look_at([7.0, -10.0, 1.5], far, 1500.0, 1920, 1080).unwrap();
        let (q1, q2) = (d1.project(far).get().unwrap(), d2.project(far).get().unwrap());
        assert_eq!(robust_checked(&mut vec![(d1, q1), (d2, q2)]), Err(Reject::Geometry));
    }

    #[test]
    fn no_triangulated_point_gives_no_error_value() {
        assert_eq!(pose3d_mean_err(0, 0.0), None, "一個點都沒成功，不能有誤差值（舊碼：NaN.max(0) → 0 → 品質 100%）");
        assert_eq!(pose3d_mean_err(4, 8.0), Some(2.0));
        assert_eq!(pose3d_mean_err(3, f64::NAN), None);
    }
}
