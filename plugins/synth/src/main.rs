//! 外掛（工具）：合成示範資料。
//!
//! 一段單打對打：近端是「你」（編號 1，右手），遠端是對手（編號 2）。16 次接球依固定順序：
//! 有墊步且早出發（好球）、沒墊步且晚出發（壞球）、腳被擋住（看不到）。
//! 用 3D 火柴人＋針孔相機投影成 2D 骨架（Halpe 26 點），再加像素雜訊。

use bm_core::contract::{CourtRec, FrameRec, Header, LabelRec, Outcome, PersonRec, Record, VideoInfo, SCHEMA};
use bm_core::court::{CourtPoint, CORNER_ORDER};
use bm_core::math::{V2, V3};
use bm_core::obs::Obs;
use bm_core::plugin::{plugin_main, Job, PluginResult};
use bm_geom::Camera;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Good,
    Bad,
    OccGood,
    OccBad,
}
use Kind::*;

fn main() {
    plugin_main(run)
}

const PATTERN: [Kind; 16] = [Good, Bad, Good, Bad, OccGood, Bad, Good, Bad, Good, OccBad, Bad, Good, OccGood, Bad, Good, OccBad];
const FPS: f64 = 60.0;
const PERIOD: f64 = 2.4;
const T_FIRST: f64 = 2.0;

mod full;

pub(crate) struct Rng(pub(crate) u64);
impl Rng {
    pub(crate) fn unit(&mut self) -> f64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    pub(crate) fn sym(&mut self) -> f64 {
        self.unit() * 2.0 - 1.0
    }
}

pub(crate) fn smooth(u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn lerp(a: V2, b: V2, s: f64) -> V2 {
    [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s]
}

/// 你在時間 t 的位置、跳起高度、腳是否被擋。
fn me_state(t: f64, jit: &[f64]) -> (V2, f64, bool) {
    let base = [0.0, -3.6];
    let k = ((t - (T_FIRST - 0.75)) / PERIOD).floor();
    if k < 0.0 || k as usize >= PATTERN.len() {
        return (base, 0.0, false);
    }
    let k = k as usize;
    let tt = T_FIRST + PERIOD * k as f64; // 對手擊球
    let kind = PATTERN[k];
    let target = if k % 2 == 0 { [1.3, -1.5] } else { [-1.3, -1.5] };
    let good = matches!(kind, Good | OccGood);
    let (start, arrive) = if good { (tt + 0.14 + jit[k], tt + 0.85) } else { (tt + 0.36 + jit[k], tt + 0.97) };
    let mut hop = 0.0;
    if good {
        let u = (t - (tt - 0.06)) / 0.10;
        if u.abs() < 1.0 {
            hop = 0.07 * (1.0 - u * u);
        }
    }
    let pos = if t < start {
        base
    } else if t < arrive {
        lerp(base, target, smooth((t - start) / (arrive - start)))
    } else if t < tt + 1.10 {
        target
    } else if t < tt + 1.70 {
        lerp(target, base, smooth((t - (tt + 1.10)) / 0.60))
    } else {
        base
    };
    let occluded = matches!(kind, OccGood | OccBad) && t > tt - 0.75 && t < tt + 0.6;
    (pos, hop, occluded)
}

fn opp_pos(t: f64) -> V2 {
    let w = 2.0 * std::f64::consts::PI;
    [0.6 * (w * t / 4.8).sin(), 3.6 + 0.4 * (w * t / 2.4).sin()]
}

/// 揮拍：手臂在「側向—鉛直」平面轉動，從後方看得到。回傳 (角度, 權重)。
fn swing(t: f64, hits: &[f64]) -> Option<(f64, f64)> {
    let th = hits.iter().copied().min_by(|a, b| (a - t).abs().partial_cmp(&(b - t).abs()).unwrap_or(std::cmp::Ordering::Equal))?;
    let dt = t - th;
    if dt.abs() >= 0.6 {
        return None;
    }
    let theta = -0.9 + 2.9 / (1.0 + (-dt / 0.045).exp());
    let w = if dt.abs() <= 0.35 { 1.0 } else { 1.0 - (dt.abs() - 0.35) / 0.25 };
    Some((theta, w))
}

/// Halpe 26 點的 3D 位置。`f`：+1 面向 +y（近端），−1 面向 −y（遠端）。
fn body(root: V2, f: f64, hop: f64, sw: Option<(f64, f64)>) -> [V3; 26] {
    let p = |lat: f64, fwd: f64, z: f64| -> V3 { [root[0] + lat * f, root[1] + fwd * f, z + hop] };
    let mut j = [
        p(0.0, 0.08, 1.62),
        p(-0.03, 0.07, 1.66),
        p(0.03, 0.07, 1.66),
        p(-0.07, 0.0, 1.64),
        p(0.07, 0.0, 1.64),
        p(-0.20, 0.0, 1.42),
        p(0.20, 0.0, 1.42),
        p(-0.25, 0.03, 1.15),
        p(0.25, 0.03, 1.15),
        p(-0.24, 0.12, 0.92),
        p(0.24, 0.12, 0.92),
        p(-0.12, 0.0, 0.92),
        p(0.12, 0.0, 0.92),
        p(-0.15, 0.05, 0.48),
        p(0.15, 0.05, 0.48),
        p(-0.14, 0.0, 0.08),
        p(0.14, 0.0, 0.08),
        p(0.0, 0.02, 1.75),
        p(0.0, 0.0, 1.50),
        p(0.0, 0.0, 0.92),
        p(-0.15, 0.14, 0.02),
        p(0.15, 0.14, 0.02),
        p(-0.20, 0.12, 0.02),
        p(0.20, 0.12, 0.02),
        p(-0.14, -0.06, 0.03),
        p(0.14, -0.06, 0.03),
    ];
    if let Some((theta, w)) = sw {
        let s = j[6];
        // 手臂向量：cosθ·上 + sinθ·（往左＝−右）
        let lat = -theta.sin() * 0.62;
        let up = theta.cos() * 0.62;
        let wrist: V3 = [s[0] + lat * f, s[1], s[2] + up];
        let elbow: V3 = [s[0] + 0.5 * lat * f + 0.05 * f, s[1], s[2] + 0.5 * up];
        for (idx, target) in [(10usize, wrist), (8usize, elbow)] {
            let r = j[idx];
            j[idx] = [r[0] + (target[0] - r[0]) * w, r[1] + (target[1] - r[1]) * w, r[2] + (target[2] - r[2]) * w];
        }
    }
    j
}

fn project_person(cam: &Camera, track: u32, joints: &[V3; 26], occluded: bool, rng: &mut Rng) -> PersonRec {
    let mut kpts = Vec::with_capacity(26);
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (i, p) in joints.iter().enumerate() {
        let lower = matches!(i, 13..=16 | 20..=25);
        match cam.project(*p) {
            Obs::Seen(q) => {
                let q = [q[0] + 0.6 * rng.sym(), q[1] + 0.6 * rng.sym()];
                x0 = x0.min(q[0]);
                y0 = y0.min(q[1]);
                x1 = x1.max(q[0]);
                y1 = y1.max(q[1]);
                kpts.push([q[0], q[1], if occluded && lower { 0.1 } else { 0.9 }]);
            }
            Obs::Unseen(_) => kpts.push([f64::NAN, f64::NAN, 0.0]),
        }
    }
    PersonRec { track, bbox: Some([x0 - 10.0, y0 - 10.0, x1 - x0 + 20.0, y1 - y0 + 20.0]), kpts: Some(kpts), named: None, racket: None, score: None }
}

fn run(job: &Job) -> Result<PluginResult, String> {
    if job.params.get("scenario").and_then(|v| v.as_str()) == Some("full") {
        return full::run(job);
    }
    let mut rng = Rng(job.param_u64("seed", 1).max(1));
    let (w, h) = (1920u32, 1080u32);
    let cam = Camera::look_at([0.0, -12.5, 5.0], [0.0, 0.0, 0.0], 1200.0, w, h).ok_or("相機設定錯誤")?;
    let n_rx = PATTERN.len();
    let duration = T_FIRST + PERIOD * n_rx as f64 + 1.5;
    let n_frames = (duration * FPS) as usize;
    let jit: Vec<f64> = (0..n_rx).map(|_| 0.03 * rng.sym()).collect();
    let opp_hits: Vec<f64> = (0..n_rx).map(|k| T_FIRST + PERIOD * k as f64).collect();
    let my_hits: Vec<f64> = opp_hits.iter().map(|t| t + 1.0).collect();

    let path = job.out("demo.perception.jsonl");
    let mut wr = BufWriter::new(File::create(&path).map_err(|e| e.to_string())?);
    let mut line = |r: &Record| -> Result<(), String> {
        let s = serde_json::to_string(r).map_err(|e| e.to_string())?;
        // JSON 不能有 NaN：看不到的點用 null
        let s = s.replace("NaN", "null");
        writeln!(wr, "{s}").map_err(|e| e.to_string())
    };
    line(&Record::Header(Header {
        schema: SCHEMA.into(),
        camera_id: 0,
        video: VideoInfo { path: None, width: w, height: h, fps: FPS, frames: None, id: None, name: None, size_bytes: None, duration_s: None },
        skeleton: "halpe26".into(),
        producer: Some(serde_json::json!({ "name": "bmcoach-synth", "version": env!("CARGO_PKG_VERSION") })),
        audio: None,
        has_end_record: false,
    }))?;
    let px = |p: CourtPoint, rng: &mut Rng| -> Result<[f64; 2], String> {
        let q = cam.project(p.position()).get().ok_or("球場點不在畫面內")?;
        Ok([q[0] + 0.5 * rng.sym(), q[1] + 0.5 * rng.sym()])
    };
    let mut corners = [[0.0; 2]; 4];
    for (i, c) in CORNER_ORDER.iter().enumerate() {
        corners[i] = px(*c, &mut rng)?;
    }
    let mut extra = BTreeMap::new();
    for c in [
        CourtPoint::NearShortServiceLeft,
        CourtPoint::NearShortServiceRight,
        CourtPoint::FarShortServiceLeft,
        CourtPoint::FarShortServiceRight,
        CourtPoint::NetLeftPostBase,
        CourtPoint::NetRightPostBase,
    ] {
        extra.insert(c.name().to_string(), px(c, &mut rng)?);
    }
    line(&Record::Court(CourtRec { corners_px: corners, conf: Some(0.95), extra }))?;

    for fi in 0..n_frames {
        let t = fi as f64 / FPS;
        let (pos_me, hop, occ) = me_state(t, &jit);
        let me = body(pos_me, 1.0, hop, swing(t, &my_hits));
        let opp = body(opp_pos(t), -1.0, 0.0, swing(t, &opp_hits));
        let persons = vec![project_person(&cam, 1, &me, occ, &mut rng), project_person(&cam, 2, &opp, false, &mut rng)];
        line(&Record::Frame(FrameRec { i: Some(fi as u64), t_us: (t * 1e6).round() as i64, persons, shuttle: None }))?;
    }
    for (k, kind) in PATTERN.iter().enumerate() {
        let outcome = if matches!(kind, Good | OccGood) { Outcome::Good } else { Outcome::Bad };
        line(&Record::Label(LabelRec { t_us: (my_hits[k] * 1e6).round() as i64, track: 1, outcome, note: None }))?;
    }
    drop(line);
    wr.flush().map_err(|e| e.to_string())?;

    // 聲音：背景雜訊＋每拍一聲；另加三聲隔壁場的（沒有揮拍，應被排除）
    let sr = 16000u32;
    let n = (duration * sr as f64) as usize;
    let mut audio: Vec<f32> = (0..n).map(|_| (0.01 * rng.sym()) as f32).collect();
    let mut click = |t: f64, amp: f64, rng: &mut Rng| {
        let s = (t * sr as f64) as usize;
        for i in 0..(0.012 * sr as f64) as usize {
            if s + i < n {
                audio[s + i] += (amp * rng.sym() * (-(i as f64) / (0.003 * sr as f64)).exp()) as f32;
            }
        }
    };
    for t in &my_hits {
        click(*t, 0.5, &mut rng);
    }
    for t in &opp_hits {
        click(*t, 0.35, &mut rng);
    }
    for t in [8.5, 18.1, 30.1] {
        click(t, 0.3, &mut rng);
    }
    bm_signal::wav::write_i16(&job.out("demo.wav"), &audio, sr)?;

    let g = PATTERN.iter().filter(|k| **k == Good).count();
    let b = PATTERN.iter().filter(|k| **k == Bad).count();
    Ok(PluginResult::ok()
        .produce("demo_perception", "demo.perception.jsonl", 1.0, 1.0, n_frames as u64)
        .produce("demo_audio", "demo.wav", 1.0, 1.0, n as u64)
        .message(format!("合成 {n_rx} 次接球：有墊步 {g}、沒墊步 {b}、腳被擋住 {}；{:.1} 秒、{n_frames} 幀", n_rx - g - b, duration)))
}
