//! 完整示範：雙機位（後方高位＋側面）、120 fps、球的 3D 飛行（含空氣阻力）、球拍 5 點、
//! 上手揮拍的發力鏈（好／手臂先發力）、跨步落地（含兩次膝內扣）、後場左側習慣用反手。
//!
//! 每支機位有自己的開機時間與時鐘誤差（機位 2 早 1.37 秒開始錄、快 50 ppm），各自一份聲音。
//! 標準答案（球種、正反手、發力鏈、膝內扣）另存在 truth.json，只給測試用，分析不會讀。

use crate::{smooth, Rng};
use bm_core::contract::{CourtRec, FrameRec, Header, LabelRec, Outcome, PersonRec, Record, VideoInfo, SCHEMA};
use bm_core::court::{CourtPoint, CORNER_ORDER};
use bm_core::math::{V2, V3};
use bm_core::obs::Obs;
use bm_core::plugin::{Job, PluginResult};
use bm_geom::Camera;
use bm_shuttle::{simulate_at, State, DEFAULT_TERMINAL_V};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};

const FPS: f64 = 120.0;
const BASE_ME: V2 = [0.0, -3.4];
const BASE_OPP: V2 = [0.0, 3.5];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    Front,
    Mid,
    Rear,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Stroke {
    Smash,
    Clear,
    Drop,
    Lift,
    Net,
    Drive,
}

impl Stroke {
    fn name(self) -> &'static str {
        match self {
            Stroke::Smash => "smash",
            Stroke::Clear => "clear",
            Stroke::Drop => "drop",
            Stroke::Lift => "lift",
            Stroke::Net => "net",
            Stroke::Drive => "drive",
        }
    }
    fn flight(self) -> f64 {
        match self {
            Stroke::Smash => 0.42,
            Stroke::Clear => 1.5,
            Stroke::Drop => 1.15,
            Stroke::Lift => 1.45,
            Stroke::Net => 0.95,
            Stroke::Drive => 0.75,
        }
    }
    /// 這拍打到對方哪一區
    fn dest(self) -> Zone {
        match self {
            Stroke::Lift | Stroke::Clear => Zone::Rear,
            Stroke::Net | Stroke::Drop => Zone::Front,
            Stroke::Smash | Stroke::Drive => Zone::Mid,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Foot {
    Good,
    Bad,
    OccGood,
    OccBad,
}

#[derive(Clone, Copy, Debug)]
enum SwingKind {
    Overhead { good: bool, behind: bool },
    Under,
    Drive,
}

#[derive(Clone, Copy, Debug)]
struct Swing {
    t_hit: f64,
    kind: SwingKind,
    backhand: bool,
}

/// 一次接球（對手出手 → 我回球）的設定。
struct Rep {
    foot: Foot,
    my_zone: Zone,
    side: f64,
    my_shot: Stroke,
    backhand: bool,
    chain_good: bool,
    behind: bool,
    valgus: bool,
}

use Foot::*;
use Stroke::*;
use Zone::*;

fn plan() -> Vec<Rep> {
    // (腳步, 我去哪, 左右, 我回什麼, 反手, 發力鏈好, 擊球點在後, 膝內扣)
    let t: [(Foot, Zone, f64, Stroke, bool, bool, bool, bool); 20] = [
        (Good, Front, 1.0, Lift, false, true, false, false),
        (Bad, Rear, -1.0, Clear, true, true, false, false),
        (Good, Mid, 1.0, Drive, false, true, false, false),
        (Bad, Front, -1.0, Net, true, true, false, true),
        (OccGood, Rear, 1.0, Smash, false, true, false, false),
        (Bad, Front, 1.0, Lift, false, true, false, false),
        (Good, Rear, -1.0, Clear, true, true, false, false),
        (Bad, Rear, 1.0, Smash, false, false, false, false),
        (Good, Front, -1.0, Lift, true, true, false, false),
        (OccBad, Rear, -1.0, Drop, true, true, false, false),
        (Bad, Front, 1.0, Net, false, true, false, true),
        (Good, Rear, 1.0, Clear, false, true, true, false),
        (OccGood, Mid, -1.0, Lift, true, true, false, false),
        (Bad, Rear, 1.0, Smash, false, false, false, false),
        (Good, Rear, -1.0, Clear, false, true, false, false),
        (OccBad, Front, 1.0, Lift, false, true, false, false),
        (Good, Rear, 1.0, Drop, false, true, false, false),
        (Bad, Rear, 1.0, Clear, false, false, true, false),
        (Good, Front, -1.0, Net, true, true, false, false),
        (Bad, Rear, -1.0, Clear, true, true, false, false),
    ];
    t.iter()
        .map(|&(foot, my_zone, side, my_shot, backhand, chain_good, behind, valgus)| Rep { foot, my_zone, side, my_shot, backhand, chain_good, behind, valgus })
        .collect()
}

fn zone_pos(z: Zone, side: f64, me: bool) -> V2 {
    let (x, y) = match z {
        Front => (1.35, 2.45),
        Mid => (0.9, 3.9),
        Rear => (1.55, 5.6),
    };
    if me {
        [side * x, -y]
    } else {
        [side * x, y]
    }
}

/// 對手站在 `zone`、把球打到我的 `dest` 區：球種由兩者決定（接殺、接平抽時是防守的挑、擋、抽）。
fn opp_stroke(zone: Zone, dest: Zone, incoming: Option<Stroke>) -> Stroke {
    if matches!(incoming, Some(Smash) | Some(Drive)) {
        return match dest {
            Rear => Lift,
            Front => Net,
            Mid => Drive,
        };
    }
    match (zone, dest) {
        (Front, Rear) => Lift,
        (Front, _) => Net,
        (_, Rear) => Clear,
        (_, Front) => Drop,
        (_, Mid) => Smash,
    }
}

fn sig(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

fn mix(a: V3, b: V3, s: f64) -> V3 {
    [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s]
}

fn norm(v: V3) -> V3 {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
    [v[0] / n, v[1] / n, v[2] / n]
}

fn add(a: V3, b: V3, k: f64) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// 一段移動：start 前在 from，arrive 時到 to，hold_end 後在 recover_end 前回到 back。
#[derive(Clone, Copy)]
struct Move {
    from: V2,
    to: V2,
    back: V2,
    start: f64,
    arrive: f64,
    hold_end: f64,
    recover_end: f64,
}

impl Move {
    fn pos(&self, t: f64) -> V2 {
        let l = |a: V2, b: V2, s: f64| [a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s];
        if t < self.start {
            self.from
        } else if t < self.arrive {
            l(self.from, self.to, smooth((t - self.start) / (self.arrive - self.start)))
        } else if t < self.hold_end {
            self.to
        } else if t < self.recover_end {
            l(self.to, self.back, smooth((t - self.hold_end) / (self.recover_end - self.hold_end)))
        } else {
            self.back
        }
    }
}

struct Player {
    facing: f64,
    moves: Vec<Move>,
    swings: Vec<Swing>,
    /// (開始, 到位, 結束, 膝內扣)
    lunges: Vec<(f64, f64, f64, bool)>,
    hops: Vec<f64>,
}

impl Player {
    fn root(&self, t: f64, base: V2) -> V2 {
        let mut p = base;
        for m in &self.moves {
            if t >= m.start {
                p = m.pos(t);
            }
        }
        p
    }

    fn hop(&self, t: f64) -> f64 {
        self.hops.iter().map(|&c| { let u = (t - c) / 0.10; if u.abs() < 1.0 { 0.07 * (1.0 - u * u) } else { 0.0 } }).fold(0.0, f64::max)
    }

    fn lunge(&self, t: f64) -> (f64, bool) {
        for &(a, b, c, v) in &self.lunges {
            if t >= a && t <= c + 0.3 {
                let w = if t < b { smooth((t - a) / (b - a)) } else if t <= c { 1.0 } else { 1.0 - smooth((t - c) / 0.3) };
                return (w, v);
            }
        }
        (0.0, false)
    }

    fn swing(&self, t: f64) -> Option<(Swing, f64)> {
        self.swings
            .iter()
            .filter(|s| t - s.t_hit > -0.75 && t - s.t_hit < 0.8)
            .min_by(|a, b| (a.t_hit - t).abs().partial_cmp(&(b.t_hit - t).abs()).unwrap_or(std::cmp::Ordering::Equal))
            .map(|s| {
                let d = t - s.t_hit;
                // 收拍放慢（0.4 秒內慢慢回到預備姿勢）
                let w = if d < -0.6 { (d + 0.75) / 0.15 } else if d > 0.4 { 1.0 - smooth((d - 0.4) / 0.4) } else { 1.0 };
                (*s, w.clamp(0.0, 1.0))
            })
    }

    /// Halpe 26 點＋球拍 5 點（世界座標）。
    fn body(&self, t: f64, base: V2) -> ([V3; 26], [V3; 5]) {
        let root = self.root(t, base);
        let f = self.facing;
        let hop = self.hop(t);
        let (wl, valgus) = self.lunge(t);
        let drop_z = 0.15 * wl;
        // 局部座標：(側向, 前後, 高)；右手持拍、往前跨右腳
        let mut j: [V3; 26] = [
            [0.0, 0.08, 1.62],
            [-0.03, 0.07, 1.66],
            [0.03, 0.07, 1.66],
            [-0.07, 0.0, 1.64],
            [0.07, 0.0, 1.64],
            [-0.20, 0.0, 1.42],
            [0.20, 0.0, 1.42],
            [-0.25, 0.03, 1.15],
            [0.25, 0.03, 1.15],
            [-0.24, 0.12, 0.92],
            [0.24, 0.12, 0.92],
            [-0.12, 0.0, 0.92],
            [0.12, 0.0, 0.92],
            [-0.15, 0.05, 0.48],
            [0.15, 0.05, 0.48],
            [-0.14, 0.0, 0.08],
            [0.14, 0.0, 0.08],
            [0.0, 0.02, 1.75],
            [0.0, 0.0, 1.50],
            [0.0, 0.0, 0.92],
            [-0.15, 0.14, 0.02],
            [0.15, 0.14, 0.02],
            [-0.20, 0.12, 0.02],
            [0.20, 0.12, 0.02],
            [-0.14, -0.06, 0.03],
            [0.14, -0.06, 0.03],
        ];
        // 上半身（含骨盆）隨跨步降低
        for (i, p) in j.iter_mut().enumerate() {
            if !matches!(i, 13..=16 | 20..=25) {
                p[2] -= drop_z;
            }
        }
        if wl > 0.0 {
            // 右腳往前跨、左腳在後；膝內扣時右膝往身體中線偏
            let lead_knee: V3 = [0.20 - if valgus { 0.14 } else { 0.0 }, 0.62, 0.45];
            let targets: [(usize, V3); 10] = [
                (16, [0.22, 0.70, 0.08]),
                (14, lead_knee),
                (21, [0.24, 0.84, 0.02]),
                (23, [0.29, 0.82, 0.02]),
                (25, [0.22, 0.64, 0.03]),
                (15, [-0.14, -0.30, 0.10]),
                (13, [-0.15, -0.15, 0.30]),
                (20, [-0.15, -0.16, 0.02]),
                (22, [-0.20, -0.18, 0.02]),
                (24, [-0.14, -0.36, 0.05]),
            ];
            for (i, tgt) in targets {
                j[i] = mix(j[i], tgt, wl);
            }
        }
        // 揮拍：骨盆、軀幹轉動，持拍手臂、球拍
        let mut racket_dir: V3 = norm([0.0, 0.5, 0.85]);
        let mut psi_p = 0.0f64;
        let mut psi_t = 0.0f64;
        if let Some((s, w)) = self.swing(t) {
            let d = t - s.t_hit;
            let sh = j[6];
            let (u, fore, shaft, pp, pt) = arm_pose(s, d);
            let elbow = add(sh, u, 0.30);
            let wrist = add(elbow, fore, 0.26);
            j[8] = mix(j[8], elbow, w);
            j[10] = mix(j[10], wrist, w);
            racket_dir = norm(mix(racket_dir, shaft, w));
            psi_p = pp * w;
            psi_t = pt * w;
        }
        // 轉動：骨盆轉髖關節，軀幹轉肩以上（繞骨盆中心的鉛直軸）
        let rot = |p: V3, a: f64| -> V3 { [p[0] * a.cos() - p[1] * a.sin(), p[0] * a.sin() + p[1] * a.cos(), p[2]] };
        for i in [11usize, 12, 19] {
            j[i] = rot(j[i], psi_p);
        }
        for i in [0usize, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 17, 18] {
            j[i] = rot(j[i], psi_t);
        }
        let racket_dir = rot(racket_dir, psi_t);
        let wrist = j[10];
        let head_c = add(wrist, racket_dir, 0.50);
        let side = norm([racket_dir[1], -racket_dir[0], 0.0]);
        let racket_local: [V3; 5] = [add(wrist, racket_dir, -0.05), add(wrist, racket_dir, 0.24), add(wrist, racket_dir, 0.67), add(head_c, side, -0.11), add(head_c, side, 0.11)];
        let to_world = |p: V3| -> V3 { [root[0] + p[0] * f, root[1] + p[1] * f, p[2] + hop] };
        let mut out = [[0.0; 3]; 26];
        for (i, p) in j.iter().enumerate() {
            out[i] = to_world(*p);
        }
        let mut rk = [[0.0; 3]; 5];
        for (i, p) in racket_local.iter().enumerate() {
            rk[i] = to_world(*p);
        }
        (out, rk)
    }
}

/// 揮拍姿勢：上臂方向、前臂方向、拍桿方向、骨盆轉角、軀幹轉角（局部座標，弧度）。
fn arm_pose(s: Swing, d: f64) -> (V3, V3, V3, f64, f64) {
    let deg = std::f64::consts::PI / 180.0;
    let mirror = |v: V3| -> V3 { if s.backhand { [-v[0], v[1], v[2]] } else { v } };
    match s.kind {
        SwingKind::Overhead { good, behind } if !s.backhand => {
            // 好：骨盆 → 軀幹 → 上臂 → 手肘 → 手腕依序；壞：手臂先發力、軀幹轉得小又晚
            let (p0, p1, cp, t0, t1, ct, cu, ce) =
                if good { (-45.0, 15.0, -0.12, -60.0, 25.0, -0.08, -0.05, -0.03) } else { (-15.0, 0.0, 0.02, -20.0, 5.0, 0.00, -0.08, -0.06) };
            let pp = (p0 + (p1 - p0) * sig((d - cp) / 0.03)) * deg;
            let pt = (t0 + (t1 - t0) * sig((d - ct) / 0.03)) * deg;
            let u_end: V3 = if behind { [0.25, -0.25, 0.93] } else { [0.25, 0.35, 0.9] };
            let u = norm(mix([0.7, -0.3, 0.65], u_end, sig((d - cu) / 0.014)));
            let fore = norm(mix([0.05, -0.75, 0.35], u_end, sig((d - ce) / 0.011)));
            let sh_end: V3 = if behind { [0.1, -0.35, 0.93] } else { [0.1, 0.6, 0.8] };
            let shaft = norm(mix([0.0, -0.8, -0.6], sh_end, sig((d + 0.012) / 0.009)));
            (u, fore, shaft, pp, pt)
        }
        SwingKind::Overhead { .. } => {
            let pp = (30.0 - 30.0 * sig((d + 0.08) / 0.03)) * deg;
            let pt = (40.0 - 40.0 * sig((d + 0.06) / 0.03)) * deg;
            let e = sig((d + 0.04) / 0.025);
            let u = norm(mix([-0.5, -0.3, 0.6], [-0.75, 0.3, 0.6], e));
            let fore = norm(mix([-0.2, -0.6, 0.3], [-0.75, 0.3, 0.6], sig((d + 0.02) / 0.02)));
            let shaft = norm(mix([-0.3, -0.5, -0.6], [-0.4, 0.5, 0.75], sig((d + 0.012) / 0.012)));
            (u, fore, shaft, pp, pt)
        }
        SwingKind::Under => {
            let e = sig((d + 0.05) / 0.022);
            let u = norm(mirror(mix([0.3, -0.3, -0.9], [0.6, 0.7, 0.2], e)));
            let shaft = norm(mirror(mix([0.2, -0.5, -0.8], [0.3, 0.9, 0.3], sig((d + 0.01) / 0.025))));
            (u, u, shaft, 0.0, 0.0)
        }
        SwingKind::Drive => {
            let e = sig((d + 0.04) / 0.018);
            let u = norm(mirror(mix([0.7, -0.5, 0.2], [0.6, 0.8, 0.2], e)));
            let shaft = norm(mirror(mix([0.6, -0.6, 0.3], [0.4, 0.9, 0.2], sig(d / 0.02))));
            (u, u, shaft, 0.0, 0.0)
        }
    }
}

fn swing_kind(zone: Zone, stroke: Stroke, good: bool, behind: bool) -> SwingKind {
    match (zone, stroke) {
        (_, Lift) | (_, Net) => SwingKind::Under,
        (_, Drive) => SwingKind::Drive,
        (Rear, _) | (Mid, Smash) | (Mid, Clear) | (Mid, Drop) => SwingKind::Overhead { good, behind },
        _ => SwingKind::Under,
    }
}

/// 從 p0 打到 p1、飛行 dur 秒：解初速（含空氣阻力），回傳初速。
fn shoot(p0: V3, p1: V3, dur: f64) -> V3 {
    let mut v = [(p1[0] - p0[0]) / dur, (p1[1] - p0[1]) / dur, (p1[2] - p0[2]) / dur + 4.9 * dur];
    for _ in 0..30 {
        let end = |v: V3| simulate_at(State { p: p0, v }, 0.0, &[dur], DEFAULT_TERMINAL_V)[0];
        let e0 = end(v);
        let r = [p1[0] - e0[0], p1[1] - e0[1], p1[2] - e0[2]];
        if r.iter().map(|x| x * x).sum::<f64>().sqrt() < 1e-4 {
            break;
        }
        // 數值雅可比
        let mut jm = [[0.0; 3]; 3];
        for k in 0..3 {
            let mut v2 = v;
            v2[k] += 1e-3;
            let e1 = end(v2);
            for i in 0..3 {
                jm[i][k] = (e1[i] - e0[i]) / 1e-3;
            }
        }
        let Some(inv) = bm_core::math::mat3_inv(&jm) else { break };
        for i in 0..3 {
            v[i] += (0..3).map(|k| inv[i][k] * r[k]).sum::<f64>();
        }
    }
    v
}

struct Cam {
    cam: Camera,
    w: u32,
    h: u32,
    /// 這支機位的時間 = (世界時間 + start) × (1 + drift)
    start: f64,
    drift: f64,
    ids: (u32, u32),
}

impl Cam {
    fn cam_time(&self, t: f64) -> f64 {
        (t + self.start) * (1.0 + self.drift)
    }
    fn world_time(&self, tc: f64) -> f64 {
        tc / (1.0 + self.drift) - self.start
    }
}

fn person(c: &Cam, track: u32, j: &[V3; 26], rk: &[V3; 5], occluded: bool, rng: &mut Rng) -> PersonRec {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    let mut kpts = Vec::with_capacity(26);
    for (i, p) in j.iter().enumerate() {
        let lower = matches!(i, 13..=16 | 20..=25);
        match c.cam.project(*p) {
            Obs::Seen(q) => {
                let q = [q[0] + 0.5 * rng.sym(), q[1] + 0.5 * rng.sym()];
                x0 = x0.min(q[0]);
                y0 = y0.min(q[1]);
                x1 = x1.max(q[0]);
                y1 = y1.max(q[1]);
                kpts.push([q[0], q[1], if occluded && lower { 0.1 } else { 0.9 }]);
            }
            Obs::Unseen(_) => kpts.push([f64::NAN, f64::NAN, 0.0]),
        }
    }
    let racket = rk
        .iter()
        .map(|p| match c.cam.project(*p) {
            Obs::Seen(q) => [q[0] + 0.7 * rng.sym(), q[1] + 0.7 * rng.sym(), 0.8],
            Obs::Unseen(_) => [f64::NAN, f64::NAN, 0.0],
        })
        .collect();
    PersonRec { track, bbox: Some([x0 - 10.0, y0 - 10.0, x1 - x0 + 20.0, y1 - y0 + 20.0]), kpts: Some(kpts), named: None, racket: Some(racket), score: None }
}

pub fn run(job: &Job) -> Result<PluginResult, String> {
    let mut rng = Rng(job.param_u64("seed", 7).max(1));
    let reps = plan();
    // ── 時間軸 ──
    let mut t_opp = Vec::new();
    let mut t_me = Vec::new();
    let mut opp_zone = Vec::new();
    let mut opp_shot = Vec::new();
    let mut t = 2.0;
    let mut oz = Mid;
    let mut incoming: Option<Stroke> = None;
    for r in &reps {
        let os = opp_stroke(oz, r.my_zone, incoming);
        incoming = Some(r.my_shot);
        t_opp.push(t);
        opp_zone.push(oz);
        opp_shot.push(os);
        let th = t + os.flight();
        t_me.push(th);
        t = th + r.my_shot.flight();
        oz = r.my_shot.dest();
    }
    let t_end = t + 1.5;
    // ── 我 ──
    let mut me = Player { facing: 1.0, moves: vec![], swings: vec![], lunges: vec![], hops: vec![] };
    for (k, r) in reps.iter().enumerate() {
        let good = matches!(r.foot, Good | OccGood);
        let delay = if good { 0.14 } else { 0.36 } + 0.03 * rng.sym();
        let start = t_opp[k] + delay;
        let arrive = (t_me[k] - 0.12).max(start + 0.25);
        let target = zone_pos(r.my_zone, r.side, true);
        me.moves.push(Move { from: BASE_ME, to: target, back: BASE_ME, start, arrive, hold_end: t_me[k] + 0.08, recover_end: t_me[k] + 0.5 });
        if good {
            me.hops.push(t_opp[k] - 0.06);
        }
        me.swings.push(Swing { t_hit: t_me[k], kind: swing_kind(r.my_zone, r.my_shot, r.chain_good, r.behind), backhand: r.backhand });
        if r.my_zone == Front {
            me.lunges.push(((arrive - 0.25).max(start), arrive, t_me[k] + 0.12, r.valgus));
        }
    }
    // ── 對手 ──
    let mut opp = Player { facing: -1.0, moves: vec![], swings: vec![], lunges: vec![], hops: vec![] };
    for k in 0..reps.len() {
        let side = if k % 2 == 0 { -1.0 } else { 1.0 };
        let target = zone_pos(opp_zone[k], side, false);
        let prev_hit = if k == 0 { 0.5 } else { t_me[k - 1] };
        let start = prev_hit + 0.2;
        let arrive = (t_opp[k] - 0.1).max(start + 0.3);
        opp.moves.push(Move { from: BASE_OPP, to: target, back: BASE_OPP, start, arrive, hold_end: t_opp[k] + 0.1, recover_end: t_opp[k] + 0.6 });
        opp.hops.push(t_me[k] - 0.05);
        opp.swings.push(Swing { t_hit: t_opp[k], kind: swing_kind(opp_zone[k], opp_shot[k], true, false), backhand: false });
        if opp_zone[k] == Front {
            opp.lunges.push((arrive - 0.25, arrive, t_opp[k] + 0.1, false));
        }
    }
    // ── 球：每一拍從擊球點飛到下一拍的擊球點 ──
    let contact = |p: &Player, base: V2, th: f64| -> V3 {
        let (_, rk) = p.body(th, base);
        [(rk[2][0] + rk[3][0] + rk[4][0]) / 3.0, (rk[2][1] + rk[3][1] + rk[4][1]) / 3.0, (rk[2][2] + rk[3][2] + rk[4][2]) / 3.0]
    };
    let mut flights: Vec<(f64, f64, V3, V3)> = Vec::new(); // (t0, t1, p0, v0)
    for k in 0..reps.len() {
        let a = contact(&opp, BASE_OPP, t_opp[k]);
        let b = contact(&me, BASE_ME, t_me[k]);
        flights.push((t_opp[k], t_me[k], a, shoot(a, b, t_me[k] - t_opp[k])));
        if k + 1 < reps.len() {
            let c = contact(&opp, BASE_OPP, t_opp[k + 1]);
            flights.push((t_me[k], t_opp[k + 1], b, shoot(b, c, t_opp[k + 1] - t_me[k])));
        }
    }
    let shuttle_at = |tw: f64| -> Option<V3> {
        let f = flights.iter().find(|f| tw >= f.0 && tw < f.1)?;
        Some(simulate_at(State { p: f.2, v: f.3 }, f.0, &[tw], DEFAULT_TERMINAL_V)[0])
    };
    // ── 機位 ──
    let cams = [
        Cam { cam: Camera::look_at([0.0, -12.5, 5.0], [0.0, 0.0, 0.0], 1200.0, 1920, 1080).ok_or("相機設定錯誤")?, w: 1920, h: 1080, start: 0.0, drift: 0.0, ids: (1, 2) },
        Cam { cam: Camera::look_at([12.0, 0.0, 4.0], [0.0, 0.0, 0.8], 1000.0, 1920, 1080).ok_or("相機設定錯誤")?, w: 1920, h: 1080, start: 1.37, drift: 50e-6, ids: (5, 8) },
    ];
    let occluded = |tw: f64| -> bool {
        reps.iter().enumerate().any(|(k, r)| matches!(r.foot, OccGood | OccBad) && tw > t_opp[k] - 0.75 && tw < t_opp[k] + 0.6)
    };
    let mut files = Vec::new();
    for (ci, c) in cams.iter().enumerate() {
        let name = format!("cam{}.perception.jsonl", ci + 1);
        let wav = format!("cam{}.wav", ci + 1);
        let path = job.out(&name);
        let mut wr = BufWriter::new(File::create(&path).map_err(|e| e.to_string())?);
        let mut line = |r: &Record| -> Result<(), String> {
            let s = serde_json::to_string(r).map_err(|e| e.to_string())?;
            writeln!(wr, "{s}").map_err(|e| e.to_string())
        };
        line(&Record::Header(Header {
            schema: SCHEMA.into(),
            camera_id: ci as u32,
            video: VideoInfo { path: None, width: c.w, height: c.h, fps: FPS, frames: None, id: None, name: None, size_bytes: None, duration_s: None },
            skeleton: "halpe26".into(),
            producer: Some(serde_json::json!({ "name": "bmcoach-synth-full", "version": env!("CARGO_PKG_VERSION") })),
            audio: Some(job.out(&wav).to_string_lossy().into_owned()),
            has_end_record: false,
        }))?;
        let mut corners = [[0.0; 2]; 4];
        for (i, cp) in CORNER_ORDER.iter().enumerate() {
            let q = c.cam.project(cp.position()).get().ok_or("球場角點不在畫面內")?;
            corners[i] = [q[0] + 0.5 * rng.sym(), q[1] + 0.5 * rng.sym()];
        }
        let mut extra = BTreeMap::new();
        for cp in [CourtPoint::NearShortServiceLeft, CourtPoint::NearShortServiceRight, CourtPoint::FarShortServiceLeft, CourtPoint::FarShortServiceRight] {
            if let Some(q) = c.cam.project(cp.position()).get() {
                extra.insert(cp.name().to_string(), [q[0] + 0.5 * rng.sym(), q[1] + 0.5 * rng.sym()]);
            }
        }
        line(&Record::Court(CourtRec { corners_px: corners, conf: Some(0.95), extra }))?;
        let tc_end = c.cam_time(t_end);
        let tc0 = c.cam_time(0.0);
        let n = ((tc_end - tc0) * FPS) as usize;
        for fi in 0..n {
            let tc = tc0 + fi as f64 / FPS;
            let tw = c.world_time(tc);
            let (jm, rm) = me.body(tw, BASE_ME);
            let (jo, ro) = opp.body(tw, BASE_OPP);
            let persons = vec![person(c, c.ids.0, &jm, &rm, ci == 0 && occluded(tw), &mut rng), person(c, c.ids.1, &jo, &ro, false, &mut rng)];
            let shuttle = shuttle_at(tw).and_then(|p| c.cam.project(p).get()).filter(|_| rng.unit() > 0.08).map(|q| [q[0] + rng.sym(), q[1] + rng.sym(), 0.7]);
            line(&Record::Frame(FrameRec { i: Some(fi as u64), t_us: (tc * 1e6).round() as i64, persons, shuttle }))?;
        }
        if ci == 0 {
            for (k, r) in reps.iter().enumerate() {
                let outcome = if matches!(r.foot, Good | OccGood) { Outcome::Good } else { Outcome::Bad };
                line(&Record::Label(LabelRec { t_us: (c.cam_time(t_me[k]) * 1e6).round() as i64, track: c.ids.0, outcome, note: None }))?;
            }
        }
        drop(line);
        wr.flush().map_err(|e| e.to_string())?;
        // 聲音：每一拍一聲（近的大聲），另加隔壁場三聲
        let sr = 16000u32;
        let dur = tc_end - tc0;
        let ns = (dur * sr as f64) as usize;
        let mut audio: Vec<f32> = (0..ns).map(|_| (0.01 * rng.sym()) as f32).collect();
        let mut click = |tw: f64, amp: f64, rng: &mut Rng| {
            let s0 = ((c.cam_time(tw) - tc0) * sr as f64) as usize;
            for i in 0..(0.012 * sr as f64) as usize {
                if s0 + i < ns {
                    audio[s0 + i] += (amp * rng.sym() * (-(i as f64) / (0.003 * sr as f64)).exp()) as f32;
                }
            }
        };
        for k in 0..reps.len() {
            click(t_me[k], if ci == 0 { 0.5 } else { 0.4 }, &mut rng);
            click(t_opp[k], if ci == 0 { 0.35 } else { 0.4 }, &mut rng);
        }
        for tw in [9.1, 23.4, 41.7] {
            click(tw, 0.3, &mut rng);
        }
        bm_signal::wav::write_i16(&job.out(&wav), &audio, sr)?;
        files.push((name, wav, n));
    }
    // ── 標準答案（測試用） ──
    let mut strokes = Vec::new();
    for (k, r) in reps.iter().enumerate() {
        strokes.push(serde_json::json!({ "t_world": t_opp[k], "hitter": "opp", "stroke": opp_shot[k].name(), "hand": "forehand" }));
        strokes.push(serde_json::json!({ "t_world": t_me[k], "hitter": "me", "stroke": r.my_shot.name(), "hand": if r.backhand { "backhand" } else { "forehand" },
            "zone": format!("{:?}", r.my_zone), "side": r.side, "chain_good": r.chain_good, "behind": r.behind, "valgus": r.valgus }));
    }
    let truth = serde_json::json!({ "cam2_start_s": cams[1].start, "cam2_drift_ppm": cams[1].drift * 1e6, "strokes": strokes });
    bm_core::plugin::write_json(&job.out("truth.json"), &truth)?;

    let n_frames = files[0].2 as u64;
    let mut res = PluginResult::ok();
    for (i, (name, wav, n)) in files.iter().enumerate() {
        res = res.produce("demo_perception", name, 1.0, 1.0, *n as u64).produce("demo_audio", wav, 1.0, 1.0, 1);
        let _ = i;
    }
    Ok(res.message(format!(
        "完整示範：2 支機位、{FPS:.0} fps、{} 次接球、{:.1} 秒（主機位 {n_frames} 幀）；含球的 3D 飛行、球拍、上手揮拍與跨步落地",
        reps.len(),
        t_end
    )))
}
