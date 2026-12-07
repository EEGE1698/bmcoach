//! 外掛：假設推算（§11.7）。

use bm_core::files::Shuttle3dFile;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::signal::kinds;
use bm_shuttle::{fit, what_if_earlier};

fn main() {
    plugin_main(run)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let f: Shuttle3dFile = read_json(&job.require_path(kinds::SHUTTLE3D)?)?;
    let dt = job.param_f64("dt_earlier", 0.15);
    let mut out = Vec::new();
    let mut too_short = 0u64;
    for (i, seg) in f.segments.iter().enumerate() {
        let times: Vec<f64> = seg.t_us.iter().map(|t| *t as f64 / 1e6).collect();
        let Some(r) = fit(&times, &seg.xyz) else { continue };
        let Some(&t_end) = times.last() else { continue };
        // 擊球前看到的軌跡比 dt 還短：推不出「早 dt 秒」的位置，這段不算（不拿別的時間頂替）
        let Some(w) = what_if_earlier(&r, t_end, dt) else {
            too_short += 1;
            continue;
        };
        out.push(serde_json::json!({
            "segment": i,
            "terminal_velocity_mps": r.u_inf,
            "fit_rmse_m": r.rmse_m,
            "contact_t_s": t_end,
            "dt_earlier_s": dt,
            "height_actual_m": w.pos_actual[2],
            "height_if_earlier_m": w.pos_earlier[2],
            "height_gain_m": w.height_gain_m,
            "note_zh": "推算：只把擊球時間往前移，不代表比賽中一定做得到"
        }));
    }
    let n = out.len() as u64;
    let short_note = if too_short > 0 { format!("；{too_short} 段擊球前看到的軌跡不到 {dt:.2} 秒，推不出來") } else { String::new() };
    if n == 0 {
        // 一段都推不出來：不交出空的結果冒充「有推算、品質 0.7」
        return Ok(PluginResult::ok().message(format!("沒有可以推算的球軌跡{short_note}")));
    }
    write_json(&job.out("whatif.json"), &out)?;
    Ok(PluginResult::ok().produce(kinds::WHATIF, "whatif.json", 0.7, 1.0, n).message(format!("推算 {n} 段軌跡{short_note}")))
}
