//! 外掛：多機位同步與校正。
//!
//! - 相機：每支機位用球場角點求單應矩陣，再估計焦距與相機位置
//! - 時間：用擊球聲對時（粗對齊＋時鐘誤差）；沒有聲音就假設同時開始錄（可信度低）
//! - 球場 180° 對調：球場前後對稱，非主機位的「近／遠」可能標反；用兩支機位看到的球員位置一致與否自動判斷

use bm_core::court::{CourtPoint, CORNER_ORDER};
use bm_core::files::{CameraCalib, CamEntry, CourtCornersFile, MulticamFile, MultiviewCalibFile, VideoMetaFile};
use bm_core::math::{V2, V3};
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::posestore::PoseStore;
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;
use bm_geom::{camera_from_court_homography, Camera, Homography};
use std::path::Path;

/// 讀一支機位的聲音；讀不了要留下原因（訊息要說得出為什麼沒對時）。
fn read_audio(path: Option<&str>) -> Result<(Vec<f32>, u32), String> {
    let p = path.ok_or_else(|| "沒有聲音檔".to_string())?;
    bm_signal::audio::read_any(Path::new(p)).map_err(|e| format!("聲音讀不了：{e}"))
}

/// 用擊球聲對時：回傳（第 0 個樣本的時間差 µs、時鐘漂移比例、可信度）。
/// 兩邊取樣率不同（例：一支 48 kHz 的 WAV、一支影片抽出來的 16 kHz）先把高的降到低的。
fn audio_sync(a: &[f32], sra: u32, b: &[f32], srb: u32) -> Result<(f64, f64, f64), String> {
    let rate = sra.min(srb);
    let a = if sra != rate { std::borrow::Cow::Owned(bm_signal::resample::to_rate(a, sra, rate)) } else { std::borrow::Cow::Borrowed(a) };
    let b = if srb != rate { std::borrow::Cow::Owned(bm_signal::resample::to_rate(b, srb, rate)) } else { std::borrow::Cow::Borrowed(b) };
    if a.is_empty() || b.is_empty() {
        return Err("聲音是空的".into());
    }
    let max_lag = (a.len().min(b.len()) as f64 / rate as f64 / 2.0).clamp(1.0, 120.0);
    let est = bm_signal::sync::estimate_offset(&a, &b, rate, max_lag).ok_or_else(|| "兩支機位的聲音找不到共同的擊球聲".to_string())?;
    let (off0_us, d) = match bm_signal::sync::estimate_drift(&a, &b, rate, est.offset_samples, 1.0, 2.0) {
        Some(dr) if dr.windows_used >= 4 && dr.drift_ppm.abs() < 500.0 => (dr.offset_us_at_zero, dr.drift_ppm * 1e-6),
        _ => (est.offset_us, 0.0),
    };
    Ok((off0_us, d, est.confidence))
}

fn main() {
    plugin_main(run)
}

struct CamCal {
    entry: CamEntry,
    meta: VideoMetaFile,
    /// (單應, 相機, 重投影誤差)，兩種方向（正常、180° 對調）
    options: Vec<(Homography, Camera, f64)>,
}

fn court_points(cc: &CourtCornersFile, flip: bool) -> (Vec<V2>, Vec<V2>, Vec<V3>) {
    let mut src = Vec::new();
    let mut dst = Vec::new();
    let mut world = Vec::new();
    let mut add = |p: CourtPoint, px: V2| {
        let w = p.position();
        let w = if flip { [-w[0], -w[1], w[2]] } else { w };
        src.push([w[0], w[1]]);
        dst.push(px);
        world.push(w);
    };
    for (i, c) in CORNER_ORDER.iter().enumerate() {
        add(*c, cc.corners_px[i]);
    }
    for (name, px) in &cc.extra {
        if let Some(p) = CourtPoint::from_name(name).filter(|p| p.on_floor()) {
            add(p, *px);
        }
    }
    (src, dst, world)
}

fn calibrate(cc: &CourtCornersFile, meta: &VideoMetaFile, flip: bool) -> Result<(Homography, Camera, f64), String> {
    let (src, dst, world) = court_points(cc, flip);
    let h = Homography::fit(&src, &dst).map_err(|e| format!("單應矩陣失敗：{e:?}"))?;
    let est = camera_from_court_homography(&h, meta.width, meta.height).map_err(|e| format!("相機估計失敗：{e:?}"))?;
    let cam = est.camera;
    let errs: Vec<f64> = world
        .iter()
        .zip(&dst)
        .filter_map(|(w, d)| cam.project(*w).get().map(|q| ((q[0] - d[0]).powi(2) + (q[1] - d[1]).powi(2)).sqrt()))
        .collect();
    let rmse = if errs.is_empty() { f64::INFINITY } else { (errs.iter().map(|e| e * e).sum::<f64>() / errs.len() as f64).sqrt() };
    Ok((h, cam, rmse))
}

/// 每個人每 0.1 秒的雙腳球場位置（參考時間軸）。
fn foot_tracks(store: &PoseStore, h_inv: &Homography, to_ref: &dyn Fn(i64) -> f64) -> Vec<(u32, Vec<(f64, V2)>)> {
    let mut out = Vec::new();
    for tr in &store.tracks {
        let mut pts = Vec::new();
        let step = ((store.fps / 10.0).round() as usize).max(1);
        for f in (0..store.n_frames()).step_by(step) {
            let l = tr.joint(f, Joint::LeftAnkle, 0.3).seen().copied();
            let r = tr.joint(f, Joint::RightAnkle, 0.3).seen().copied();
            let p = match (l, r) {
                (Some(a), Some(b)) => [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
                (Some(a), None) | (None, Some(a)) => a,
                _ => continue,
            };
            if let Some(c) = h_inv.apply(p) {
                pts.push((to_ref(store.times_us[f]), c));
            }
        }
        out.push((tr.id, pts));
    }
    out
}

/// 兩組球員軌跡的最佳配對距離中位數（越小越一致）。
fn agreement(a: &[(u32, Vec<(f64, V2)>)], b: &[(u32, Vec<(f64, V2)>)]) -> f64 {
    let mut costs = Vec::new();
    for (_, pa) in a {
        let mut best = f64::INFINITY;
        for (_, pb) in b {
            let mut ds = Vec::new();
            for (t, p) in pa {
                let near = pb.iter().min_by(|x, y| (x.0 - t).abs().partial_cmp(&(y.0 - t).abs()).unwrap_or(std::cmp::Ordering::Equal));
                if let Some((tq, q)) = near {
                    if (tq - t).abs() < 80_000.0 {
                        ds.push(((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt());
                    }
                }
            }
            if ds.len() >= 5 {
                let m = bm_core::math::median(&mut ds).unwrap_or(f64::INFINITY);
                best = best.min(m);
            }
        }
        if best.is_finite() {
            costs.push(best);
        }
    }
    if costs.is_empty() {
        f64::INFINITY
    } else {
        bm_core::math::median(&mut costs).unwrap_or(f64::INFINITY)
    }
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let mc: MulticamFile = read_json(&job.require_path(kinds::MULTICAM)?)?;
    let mut cals = Vec::new();
    let mut notes = Vec::new();
    for e in &mc.cameras {
        let meta: VideoMetaFile = read_json(Path::new(&e.video_meta))?;
        let Some(ccp) = &e.court_corners else {
            notes.push(format!("機位 {} 沒有球場角點，無法校正，略過", e.camera_id + 1));
            continue;
        };
        let cc: CourtCornersFile = read_json(Path::new(ccp))?;
        let mut options = Vec::new();
        for flip in [false, true] {
            match calibrate(&cc, &meta, flip) {
                Ok(o) => options.push(o),
                Err(err) => notes.push(format!("機位 {}：{err}", e.camera_id + 1)),
            }
        }
        if options.is_empty() {
            continue;
        }
        cals.push(CamCal { entry: e.clone(), meta, options });
    }
    if cals.len() < 2 {
        return Err(format!("能校正的機位不到 2 支（{}）", notes.join("；")));
    }
    // 參考機位：第一支（主機位），用正常方向
    let ref_meta = cals[0].meta.clone();
    let ref_audio = read_audio(cals[0].entry.audio.as_deref());
    let ref_store = PoseStore::read_from(Path::new(&cals[0].entry.pose2d)).map_err(|e| format!("讀主機位骨架失敗：{e}"))?;
    let ref_f0 = ref_store.times_us.first().copied().unwrap_or(0) as f64;
    let ref_h_inv = cals[0].options[0].0.inverse().ok_or("主機位單應矩陣不可逆")?;
    let ref_feet = foot_tracks(&ref_store, &ref_h_inv, &|t| t as f64);

    let mut out = Vec::new();
    let mut min_conf = 1.0f64;
    for (k, c) in cals.iter().enumerate() {
        let store = PoseStore::read_from(Path::new(&c.entry.pose2d)).map_err(|e| format!("讀機位 {} 骨架失敗：{e}", c.entry.camera_id + 1))?;
        let f0 = store.times_us.first().copied().unwrap_or(0) as f64;
        // 時間：t_ref = scale·t_cam + shift
        let (scale, shift, conf, method) = if k == 0 {
            (1.0, 0.0, 1.0, "reference".to_string())
        } else {
            let audio = read_audio(c.entry.audio.as_deref());
            let sync = match (&ref_audio, &audio) {
                (Ok((a, sr)), Ok((b, srb))) => audio_sync(a, *sr, b, *srb),
                (Err(e), _) => Err(format!("參考機位（機位 {}）的聲音：{e}", cals[0].entry.camera_id + 1)),
                (_, Err(e)) => Err(e.clone()),
            };
            match sync {
                Ok((off0_us, d, conf)) => {
                    // 聲音第 0 個樣本＝那支機位第一幀的時間
                    let scale = 1.0 / (1.0 + d);
                    let shift = ref_f0 - (f0 + off0_us) * scale;
                    (scale, shift, conf, "audio".to_string())
                }
                Err(why) => {
                    notes.push(format!("機位 {} 沒辦法用聲音對時（{why}），假設同時開始錄", c.entry.camera_id + 1));
                    (1.0, ref_f0 - f0, 0.2, "none".to_string())
                }
            }
        };
        min_conf = min_conf.min(conf);
        // 方向：主機位用正常方向；其他機位選球員位置跟主機位一致的那個
        let pick = if k == 0 || c.options.len() == 1 {
            0
        } else {
            let scores: Vec<f64> = c
                .options
                .iter()
                .map(|(h, _, _)| match h.inverse() {
                    Some(hi) => agreement(&ref_feet, &foot_tracks(&store, &hi, &|t| scale * t as f64 + shift)),
                    None => f64::INFINITY,
                })
                .collect();
            if scores[1] + 0.3 < scores[0] {
                notes.push(format!("機位 {} 的球場前後標反了，已自動對調（位置差 {:.2} m → {:.2} m）", c.entry.camera_id + 1, scores[0], scores[1]));
                1
            } else {
                0
            }
        };
        let (_, cam, rmse) = &c.options[pick];
        out.push(CameraCalib {
            camera_id: c.entry.camera_id,
            width: c.meta.width,
            height: c.meta.height,
            f: cam.f,
            cx: cam.cx,
            cy: cam.cy,
            r: cam.r,
            t: cam.t,
            center_m: cam.center(),
            reproj_rmse_px: *rmse,
            time_scale: scale,
            time_shift_us: shift,
            sync_confidence: conf,
            sync_method: method,
        });
    }
    let _ = ref_meta;
    let n = out.len() as u64;
    let worst = out.iter().map(|c| c.reproj_rmse_px).fold(0.0, f64::max);
    let quality = (1.0 / (1.0 + worst / 5.0)).min(min_conf.max(0.2));
    let mut msg = Vec::new();
    for c in &out {
        let tm = if c.sync_method == "reference" {
            "主機位".to_string()
        } else {
            format!("時間差 {:+.3} 秒、時鐘差 {:+.0} ppm（{}，可信度 {:.2}）", -c.time_shift_us / 1e6, (1.0 / c.time_scale - 1.0) * 1e6, if c.sync_method == "audio" { "擊球聲" } else { "未對時" }, c.sync_confidence)
        };
        msg.push(format!(
            "機位 {}：相機約在 ({:.1}, {:.1}) m、高 {:.1} m，焦距 {:.0} px，誤差 {:.2} px；{tm}",
            c.camera_id + 1,
            c.center_m[0],
            c.center_m[1],
            c.center_m[2],
            c.f,
            c.reproj_rmse_px
        ));
    }
    write_json(&job.out("multiview_calib.json"), &MultiviewCalibFile { reference: out[0].camera_id, cameras: out })?;
    let mut res = PluginResult::ok().produce(kinds::MULTIVIEW_CALIB, "multiview_calib.json", quality, 1.0, n);
    for m in msg.into_iter().chain(notes) {
        res = res.message(m);
    }
    Ok(res.metric("multiview.cameras", n as f64).metric("multiview.worst_reproj_px", worst))
}

#[cfg(test)]
mod audio_sync_tests {
    use super::audio_sync;

    fn clicks(rate: u32, dur_s: f64, times: &[f64]) -> Vec<f32> {
        let n = (dur_s * rate as f64) as usize;
        let mut x: Vec<f32> = (0..n).map(|i| 0.002 * (((i * 7919) % 101) as f32 / 50.0 - 1.0)).collect();
        for &t in times {
            let s = (t * rate as f64) as usize;
            for k in 0..(rate as usize / 160) {
                if s + k < n {
                    x[s + k] += 0.8 * (-(k as f32) / (rate as f32 / 2000.0)).exp() * if k % 2 == 0 { 1.0 } else { -1.0 };
                }
            }
        }
        x
    }

    /// 一支是 48 kHz 的 WAV、一支是影片抽出來的 16 kHz：以前取樣率不同就放棄對時（假設同時開始錄）。
    #[test]
    fn different_sample_rates_still_sync() {
        let hits = [1.0, 2.3, 3.1, 4.7, 6.2, 7.9, 9.4, 11.0, 12.6, 14.1];
        let a = clicks(48000, 16.0, &hits);
        // 第二支晚 0.4 秒開始錄：同一聲擊球在它的時間軸上早 0.4 秒
        let b_hits: Vec<f64> = hits.iter().map(|t| t - 0.4).collect();
        let b = clicks(16000, 16.0, &b_hits);
        let (off0_us, drift, conf) = audio_sync(&a, 48000, &b, 16000).expect("要對得上");
        // 換回參考機位的時間：t_ref = t_cam − off0（同主程式的換算，shift 裡扣掉 off0）
        let mapped = 0.6e6 - off0_us;
        assert!((mapped - 1.0e6).abs() < 2000.0, "對時誤差太大：off0 = {off0_us} µs");
        assert!(drift.abs() < 1e-4 && conf > 0.3, "drift {drift}、conf {conf}");
    }

    #[test]
    fn no_common_hits_reports_a_reason() {
        let a = clicks(16000, 8.0, &[]);
        let b = clicks(16000, 8.0, &[]);
        let e = audio_sync(&a, 16000, &b, 16000);
        assert!(e.is_err() || e.as_ref().unwrap().2 < 0.3, "沒有擊球聲不能給高可信度：{e:?}");
    }
}
