//! 外掛：球場標定。

use bm_core::court::{CourtPoint, CORNER_ORDER};
use bm_core::files::{CameraSummary, CourtCornersFile, CourtMapFile, VideoMetaFile};
use bm_core::math::V2;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use bm_geom::{camera_from_court_homography, Homography};

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let cc: CourtCornersFile = read_json(&job.require_path(kinds::COURT_CORNERS)?)?;
    // 四點一定能剛好擬合出單應矩陣（誤差 ≈ 0），順序錯了也看不出來，要先擋
    if let Some(why) = bm_core::court::corner_order_problem(&cc.corners_px) {
        return Err(format!("球場角點有問題：{why}"));
    }
    let vm: Option<VideoMetaFile> = job.input_path(kinds::VIDEO_META).map(|p| read_json(&p)).transpose()?;
    let mut src: Vec<V2> = Vec::new();
    let mut dst: Vec<V2> = Vec::new();
    for (i, cp) in CORNER_ORDER.iter().enumerate() {
        let w = cp.position();
        src.push([w[0], w[1]]);
        dst.push(cc.corners_px[i]);
    }
    let mut ignored = Vec::new();
    for (name, px) in &cc.extra {
        match CourtPoint::from_name(name) {
            Some(cp) if cp.on_floor() => {
                let w = cp.position();
                src.push([w[0], w[1]]);
                dst.push(*px);
            }
            Some(_) => ignored.push(format!("{name}（不在地面，單應矩陣不用）")),
            None => ignored.push(format!("{name}（不認得的點名）")),
        }
    }
    let h = Homography::fit(&src, &dst).map_err(|e| e.to_string())?;
    let inv = h.inverse().ok_or("單應矩陣不可逆")?;
    let rmse = h.rmse(&src, &dst);
    let verifiable = src.len() > 4;
    let mut quality = if verifiable { (1.0 / (1.0 + rmse / 3.0)).clamp(0.0, 1.0) } else { 0.8 };
    let mut res = PluginResult::ok();
    let camera = match &vm {
        Some(v) => match camera_from_court_homography(&h, v.width, v.height) {
            Ok(est) => {
                let c = est.camera.center();
                if !(0.5..=30.0).contains(&c[2]) {
                    quality *= 0.5;
                    res = res.message(format!("估出的相機高度 {:.1} m 不合理，角點可能標錯", c[2]));
                }
                Some(CameraSummary { f_px: est.camera.f, center_m: c })
            }
            Err(e) => {
                res = res.message(format!("相機估計略過：{e}"));
                None
            }
        },
        None => None,
    };
    write_json(
        &job.out("court_map.json"),
        &CourtMapFile { h_court_to_image: h.m, h_image_to_court: inv.m, rmse_px: rmse, n_points: src.len(), verifiable, camera: camera.clone() },
    )?;
    res = res.produce(kinds::COURT_MAP, "court_map.json", quality, 1.0, src.len() as u64);
    if verifiable {
        res = res.message(format!("{} 個已知點，重投影誤差 {:.2} px", src.len(), rmse));
    } else {
        res = res.message("只有四個角點，剛好決定單應矩陣，無法驗算誤差；多標發球線或網柱可以驗算".to_string());
    }
    if let Some(c) = camera {
        res = res.message(format!(
            "相機約在 ({:.1}, {:.1}) m、高 {:.1} m，焦距 {:.0} px",
            c.center_m[0], c.center_m[1], c.center_m[2], c.f_px
        ));
    }
    for i in ignored {
        res = res.message(format!("略過 {i}"));
    }
    Ok(res)
}
