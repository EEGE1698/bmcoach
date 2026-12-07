//! 分腿墊步與第一步啟動（§5.3 啟動階段）。
//!
//! 單機位 2D 的限制：腳離地時，用地面單應換算出來的位置會往遠處偏（腳越高偏越多），
//! 所以「跳」與「往前走」只能靠時間形狀分辨：墊步是雙腳同步上升又落回原位，移動則不會回來。

use crate::view::View;
use bm_core::files::{FirstStepInfo, SplitStepInfo};
use bm_core::math::{apply_h, dist2, median, M3, V2};
use bm_core::obs::{Obs, Unseen};
use bm_core::skeleton::Joint;
use bm_core::time::{s_to_us, us_to_s, TimeUs};
use bm_signal::filter::filtfilt_obs_t;

const ANKLES: [Joint; 2] = [Joint::LeftAnkle, Joint::RightAnkle];

/// 第一步偵測參數（暫定值）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstStepParams {
    /// 參考位置取樣區間（相對對手擊球，秒）
    pub ref_from_s: f64,
    pub ref_to_s: f64,
    /// 從何時開始找（允許預判，略早於對手擊球）
    pub search_from_s: f64,
    pub horizon_s: f64,
    /// 移動門檻（球場座標，公尺）
    pub move_thr_m: f64,
    /// 回推起點的門檻（公尺）；以位移 3 cm 為起點，會略晚於真正離地
    pub start_thr_m: f64,
    /// 沒有球場標定時改用身高比例
    pub move_thr_body: f64,
    pub start_thr_body: f64,
    /// 超過門檻要持續多久才算出發（秒；用時間不用幀數，高幀率、可變幀率都一樣）
    pub sustain_s: f64,
    pub min_visible: f64,
    pub smooth_hz: f64,
}

impl Default for FirstStepParams {
    fn default() -> Self {
        FirstStepParams {
            ref_from_s: -0.40,
            ref_to_s: -0.20,
            search_from_s: -0.15,
            horizon_s: 1.0,
            move_thr_m: 0.30,
            start_thr_m: 0.03,
            move_thr_body: 0.15,
            start_thr_body: 0.015,
            sustain_s: 0.066,
            min_visible: 0.7,
            smooth_hz: 8.0,
        }
    }
}

/// 對手擊球後，第一步什麼時候出發。
/// 回傳：`Seen(Some)`＝有移動（含延遲）、`Seen(None)`＝這段時間沒有移動、`Unseen`＝看不到。
pub fn first_step(v: &View, t_ref: TimeUs, img_to_court: Option<&M3>, p: &FirstStepParams) -> Obs<Option<FirstStepInfo>> {
    first_step_after(v, t_ref, img_to_court, p, None)
}

/// 同 `first_step`，但知道這一球有墊步：
/// 腳離地時，地面單應換算的位置會往遠處偏（看起來像在移動），所以
/// 參考位置取在起跳前（不夠就用落地後一小段）、從落地之後才開始找出發，出發點也不早於落地。
pub fn first_step_after(v: &View, t_ref: TimeUs, img_to_court: Option<&M3>, p: &FirstStepParams, split: Option<&SplitStepInfo>) -> Obs<Option<FirstStepInfo>> {
    let s = v.store;
    let range = s.frames_between(t_ref + s_to_us(p.ref_from_s), t_ref + s_to_us(p.horizon_s));
    if range.len() < 8 || !covers(s, &range, t_ref + s_to_us(p.ref_from_s), t_ref + s_to_us(p.horizon_s)) {
        return Obs::Unseen(Unseen::NoData);
    }
    let raw: Vec<Obs<V2>> = range.clone().map(|f| v.mid(f, Joint::LeftAnkle, Joint::RightAnkle)).collect();
    let seen = raw.iter().filter(|o| o.is_seen()).count();
    if (seen as f64) < p.min_visible * raw.len() as f64 {
        return Obs::Unseen(v.dominant_unseen(range, &ANKLES));
    }
    let (pts, court_units): (Vec<Obs<V2>>, bool) = match img_to_court {
        Some(h) => (
            raw.iter()
                .map(|o| o.and_then(|q| apply_h(h, q).map(Obs::Seen).unwrap_or(Obs::Unseen(Unseen::Inconsistent))))
                .collect(),
            true,
        ),
        None => match v.median_body_px(range.clone()) {
            Some(b) => (raw.iter().map(|o| o.map(|q| [q[0] / b, q[1] / b])).collect(), false),
            None => return Obs::Unseen(Unseen::NoData),
        },
    };
    let xs: Vec<Obs<f64>> = pts.iter().map(|o| o.map(|q| q[0])).collect();
    let ys: Vec<Obs<f64>> = pts.iter().map(|o| o.map(|q| q[1])).collect();
    // 依實際時間戳濾波（可變幀率也對）
    let times: Vec<i64> = range.clone().map(|f| s.times_us[f]).collect();
    let xs = filtfilt_obs_t(&times, &xs, p.smooth_hz, 7);
    let ys = filtfilt_obs_t(&times, &ys, p.smooth_hz, 7);
    let pts: Vec<Obs<V2>> = xs.iter().zip(&ys).map(|(x, y)| x.zip(*y).map(|(a, b)| [a, b])).collect();

    let collect = |a: TimeUs, b: TimeUs| -> (Vec<f64>, Vec<f64>) {
        let mut rx = Vec::new();
        let mut ry = Vec::new();
        for (k, &t) in times.iter().enumerate() {
            if t >= a && t <= b {
                if let Some(q) = pts[k].get() {
                    rx.push(q[0]);
                    ry.push(q[1]);
                }
            }
        }
        (rx, ry)
    };
    let (r0, mut r1) = (t_ref + s_to_us(p.ref_from_s), t_ref + s_to_us(p.ref_to_s));
    if let Some(sp) = split {
        r1 = r1.min(sp.takeoff_t - 30_000);
    }
    let (mut rx, mut ry) = collect(r0, r1);
    if rx.len() < 3 {
        if let Some(sp) = split {
            // 起跳前看不到：墊步是原地跳，落地後一小段就是站位
            (rx, ry) = collect(sp.landing_t + 20_000, sp.landing_t + 100_000);
        }
    }
    if rx.len() < 3 {
        return Obs::Unseen(Unseen::NoData);
    }
    let ref_pts: Vec<V2> = rx.iter().zip(&ry).map(|(x, y)| [*x, *y]).collect();
    let refp = [median(&mut rx).unwrap_or(0.0), median(&mut ry).unwrap_or(0.0)];
    let (move_thr, start_thr) = if court_units { (p.move_thr_m, p.start_thr_m) } else { (p.move_thr_body, p.start_thr_body) };
    // 站位要穩：參考區間內人還在動（例如上一拍的回位還沒走完），「離參考位置 3 cm」就不代表出發，
    // 回推還會一路退進回位的路徑。這時第一步量不準，回「不一致」，不給數字。
    let spread = ref_pts.iter().map(|q| dist2(*q, refp)).fold(0.0, f64::max);
    if spread > 3.0 * start_thr {
        return Obs::Unseen(Unseen::Inconsistent);
    }
    let disp: Vec<Obs<f64>> = pts.iter().map(|o| o.map(|q| dist2(q, refp))).collect();
    let mut t_search = t_ref + s_to_us(p.search_from_s);
    let floor_t = split.map(|sp| sp.landing_t).unwrap_or(i64::MIN);
    t_search = t_search.max(floor_t);
    let sustain = s_to_us(p.sustain_s);
    for k in 0..times.len() {
        if times[k] < t_search {
            continue;
        }
        // 從這一幀起，持續 sustain_s 都超過門檻（至少兩幀、中間看不到就不算）
        let mut ok = true;
        let mut cnt = 0;
        for d in k..times.len() {
            if times[d] - times[k] > sustain {
                break;
            }
            match disp[d].get() {
                Some(x) if x > move_thr => cnt += 1,
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        let reached_end = times.last().is_some_and(|&tl| tl - times[k] < sustain);
        if ok && cnt >= 2 && !reached_end {
            let mut j = k;
            while j > 0 && times[j - 1] >= floor_t {
                match disp[j - 1].get() {
                    Some(x) if x > start_thr => j -= 1,
                    _ => break,
                }
            }
            let start_t = times[j];
            return Obs::Seen(Some(FirstStepInfo { start_t, delay_s: us_to_s(start_t - t_ref), court_units }));
        }
    }
    // 資料在觀察期結束前就斷了（錄影提早停、片段結尾）：沒看到出發不等於沒有出發
    let data_end = times.last().copied().unwrap_or(i64::MIN);
    if data_end < t_ref + s_to_us(p.horizon_s) - s_to_us(0.1) {
        return Obs::Unseen(Unseen::NoData);
    }
    Obs::Seen(None)
}

/// 分腿墊步偵測參數（暫定值）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitStepParams {
    pub pre_s: f64,
    pub post_s: f64,
    /// 站姿基準取樣區間（相對對手擊球）
    pub base_from_s: f64,
    pub base_to_s: f64,
    /// 最小跳起高度（身高比例）
    pub min_amp_body: f64,
    /// 左右腳最高點的最大時間差；超過就是走路不是墊步
    pub max_lr_dt_s: f64,
    /// 回落到最高點的這個比例以下算落地
    pub land_frac: f64,
    pub min_visible: f64,
    /// 基準區間裡腳踝高度的起伏（第 90 減第 10 百分位，身高比例）超過這個就是還在移動、基準不可靠
    pub max_base_spread_body: f64,
}

impl Default for SplitStepParams {
    fn default() -> Self {
        SplitStepParams {
            pre_s: 0.45,
            post_s: 0.20,
            base_from_s: -0.70,
            base_to_s: -0.45,
            min_amp_body: 0.012,
            max_lr_dt_s: 0.08,
            land_frac: 0.4,
            min_visible: 0.7,
            max_base_spread_body: 0.03,
        }
    }
}

/// 這段幀有沒有真的涵蓋 [from, to]（頭尾各容許 1.5 幀、至少 20 ms 的落差）。
/// 用時間判斷：120／240 fps 的影片，幀數夠多不代表時間夠長。
fn covers(s: &bm_core::posestore::PoseStore, r: &std::ops::Range<usize>, from: TimeUs, to: TimeUs) -> bool {
    if r.is_empty() {
        return false;
    }
    let tol = ((1.5e6 / s.fps.max(1.0)) as i64).max(20_000);
    s.times_us[r.start] <= from + tol && s.times_us[r.end - 1] >= to - tol
}

/// 對手擊球前後有沒有分腿墊步。`stop_before`：第一步出發時間（之後的上升算移動，不算墊步）。
/// 回傳：`Seen(Some)`＝有（含落地時機）、`Seen(None)`＝沒有、`Unseen`＝看不到。
pub fn split_step(v: &View, t_ref: TimeUs, stop_before: Option<TimeUs>, p: &SplitStepParams) -> Obs<Option<SplitStepInfo>> {
    let s = v.store;
    let mut w_end = t_ref + s_to_us(p.post_s);
    if let Some(sb) = stop_before {
        w_end = w_end.min(sb);
    }
    let w = s.frames_between(t_ref - s_to_us(p.pre_s), w_end);
    let b = s.frames_between(t_ref + s_to_us(p.base_from_s), t_ref + s_to_us(p.base_to_s));
    // 看時間不看幀數：高幀率影片在擊球後 30 ms 就斷掉，幀數夠多也看不出有沒有墊步
    if w.len() < 5 || !covers(s, &w, t_ref - s_to_us(p.pre_s), w_end) {
        return Obs::Unseen(Unseen::NoData);
    }
    let yl: Vec<Obs<f64>> = w.clone().map(|f| v.joint(f, Joint::LeftAnkle).map(|q| q[1])).collect();
    let yr: Vec<Obs<f64>> = w.clone().map(|f| v.joint(f, Joint::RightAnkle).map(|q| q[1])).collect();
    let vis = yl.iter().zip(&yr).filter(|(a, c)| a.is_seen() && c.is_seen()).count();
    if (vis as f64) < p.min_visible * w.len() as f64 {
        return Obs::Unseen(v.dominant_unseen(w, &ANKLES));
    }
    let body = match v.median_body_px(b.start.min(w.start)..w.end) {
        Some(x) => x,
        None => return Obs::Unseen(Unseen::NoData),
    };
    // 基準區間（擊球前 0.70–0.45 秒）腳踝要站穩：上一拍還在回位、腳一直動，基準高度就不準，
    // 墊步會被漏掉——這一球看不出來，不判成「沒有墊步」
    let spread = |j: Joint| -> Option<f64> {
        let mut ys: Vec<f64> = b.clone().filter_map(|f| v.joint(f, j).get().map(|q| q[1])).collect();
        if ys.len() < 3 {
            return None;
        }
        ys.sort_by(f64::total_cmp);
        let q = |x: f64| ys[((ys.len() - 1) as f64 * x).round() as usize];
        Some(q(0.9) - q(0.1))
    };
    if ANKLES.iter().any(|&j| spread(j).is_some_and(|sp| sp > p.max_base_spread_body * body)) {
        return Obs::Unseen(Unseen::LowObservability);
    }
    let base = |j: Joint| -> Option<f64> {
        let mut vals: Vec<f64> = b.clone().filter_map(|f| v.joint(f, j).get().map(|q| q[1])).collect();
        if vals.len() < 3 {
            vals = w.clone().take(5).filter_map(|f| v.joint(f, j).get().map(|q| q[1])).collect();
        }
        median(&mut vals)
    };
    let (bl, br) = match (base(Joint::LeftAnkle), base(Joint::RightAnkle)) {
        (Some(a), Some(c)) => (a, c),
        _ => return Obs::Unseen(Unseen::NoData),
    };
    // 畫面 y 向下，所以「往上」＝基準 − y
    let ul: Vec<Obs<f64>> = yl.iter().map(|o| o.map(|y| bl - y)).collect();
    let ur: Vec<Obs<f64>> = yr.iter().map(|o| o.map(|y| br - y)).collect();
    let amp_thr = p.min_amp_body * body;
    let argmax = |u: &[Obs<f64>]| -> Option<(usize, f64)> {
        u.iter()
            .enumerate()
            .filter_map(|(i, o)| o.get().map(|x| (i, x)))
            .max_by(|a, c| a.1.partial_cmp(&c.1).unwrap_or(std::cmp::Ordering::Equal))
    };
    if argmax(&ul).is_none() || argmax(&ur).is_none() {
        return Obs::Unseen(Unseen::NoData);
    }
    let both: Vec<Obs<f64>> = ul.iter().zip(&ur).map(|(a, c)| a.zip(*c).map(|(x, y)| x.min(y))).collect();
    // 依時間找第一個「雙腳一起離地、又落回原位」的峰，不是整段的最高點：
    // 墊步之後馬上往後退時，後退在畫面上的「上升」可能比墊步還高，取最高點會把墊步漏掉
    let val = |i: usize| both[i].get();
    let max_air = s_to_us(0.5);
    let mut k = 0;
    while k < both.len() {
        let Some(amp) = val(k) else {
            k += 1;
            continue;
        };
        let left_ok = k == 0 || val(k - 1).map_or(true, |x| x <= amp);
        let right_ok = k + 1 >= both.len() || val(k + 1).map_or(true, |x| x < amp);
        if amp < amp_thr || !left_ok || !right_ok {
            k += 1;
            continue;
        }
        let low = p.land_frac * amp;
        let Some(li) = (k + 1..both.len()).find(|&i| val(i).is_some_and(|x| x <= low)) else {
            break; // 沒落回原位：是移動，不是墊步
        };
        let ti = (0..k).rev().find(|&i| val(i).is_some_and(|x| x <= low)).unwrap_or(0);
        let (takeoff_t, landing_t) = (s.times_us[w.start + ti], s.times_us[w.start + li]);
        // 左右腳各自的最高點要差不多同時（走路是一腳一腳）
        let peak_in = |u: &[Obs<f64>]| argmax(&u[ti..=li]).map(|(i, x)| (ti + i, x));
        let sync = match (peak_in(&ul), peak_in(&ur)) {
            (Some((a, va)), Some((c, vc))) => {
                va >= amp_thr && vc >= amp_thr && (s.times_us[w.start + a] - s.times_us[w.start + c]).abs() <= s_to_us(p.max_lr_dt_s)
            }
            _ => false,
        };
        if sync && landing_t - takeoff_t <= max_air {
            return Obs::Seen(Some(SplitStepInfo { takeoff_t, landing_t, landing_rel_s: us_to_s(landing_t - t_ref), amp_body: amp / body }));
        }
        k = li + 1;
    }
    Obs::Seen(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::posestore::PoseStore;

    /// 站在 (960, 700) 附近、身高 200 px 的人；可指定跳與往前移動。
    fn scene(hop_at: Option<f64>, move_at: Option<f64>, occlude: bool) -> PoseStore {
        let fps = 60.0;
        let n = 120;
        let times: Vec<i64> = (0..n).map(|i| s_to_us(i as f64 / fps)).collect();
        let mut s = PoseStore::new(1920, 1080, fps, times);
        let tr = s.track_mut_or_insert(1);
        for i in 0..n {
            let t = i as f64 / fps;
            let mut lift = 0.0;
            if let Some(h) = hop_at {
                let u = (t - h) / 0.10; // 0.2 s 的跳
                if u.abs() < 1.0 {
                    lift = 10.0 * (1.0 - u * u);
                }
            }
            let mut fwd = 0.0;
            if let Some(m) = move_at {
                if t > m {
                    fwd = ((t - m) * 120.0).min(60.0);
                }
            }
            let conf = if occlude && (0.6..1.4).contains(&t) { 0.1 } else { 0.9 };
            tr.set(i, Joint::LeftAnkle, 950.0, 700.0 - lift - fwd, conf);
            tr.set(i, Joint::RightAnkle, 970.0, 700.0 - lift - fwd, conf);
            tr.set_bbox_h(i, 200.0);
        }
        s
    }

    #[test]
    fn high_fps_clip_cut_right_after_the_hit_is_unseen_not_absent() {
        // 240 fps，資料在對手擊球後 30 ms 就斷：幀數很多，但墊步的窗只看到一點點
        let fps = 240.0;
        let n = (1.03 * fps) as usize;
        let times: Vec<i64> = (0..n).map(|i| s_to_us(i as f64 / fps)).collect();
        let mut s = PoseStore::new(1920, 1080, fps, times);
        let tr = s.track_mut_or_insert(1);
        for i in 0..n {
            tr.set(i, Joint::LeftAnkle, 950.0, 700.0, 0.9);
            tr.set(i, Joint::RightAnkle, 970.0, 700.0, 0.9);
            tr.set_bbox_h(i, 200.0);
        }
        let v = View::new(&s, 1, 0.3).unwrap();
        assert_eq!(split_step(&v, s_to_us(1.0), None, &SplitStepParams::default()), Obs::Unseen(Unseen::NoData));
    }

    #[test]
    fn still_recovering_during_the_baseline_is_unseen_not_absent() {
        // 擊球前 0.70–0.45 秒還在回位（腳一高一低地動），之後才墊步
        let mut s = scene(Some(1.0), None, false);
        let tr = s.tracks.iter_mut().find(|t| t.id == 1).unwrap();
        for i in 15..36 {
            let up = if (i / 4) % 2 == 0 { 24.0 } else { 0.0 };
            tr.set(i, Joint::LeftAnkle, 950.0, 700.0 - up, 0.9);
            tr.set(i, Joint::RightAnkle, 970.0, 700.0 - (24.0 - up), 0.9);
        }
        let v = View::new(&s, 1, 0.3).unwrap();
        assert_eq!(split_step(&v, s_to_us(1.0), None, &SplitStepParams::default()), Obs::Unseen(Unseen::LowObservability));
    }

    #[test]
    fn detects_split_step_and_timing() {
        let s = scene(Some(1.0), None, false);
        let v = View::new(&s, 1, 0.3).unwrap();
        let r = split_step(&v, s_to_us(1.0), None, &SplitStepParams::default());
        let info = r.get().flatten().expect("應該偵測到墊步");
        assert!((info.landing_rel_s - 0.08).abs() < 0.04, "落地 {}", info.landing_rel_s);
    }

    #[test]
    fn no_hop_is_seen_none() {
        let s = scene(None, None, false);
        let v = View::new(&s, 1, 0.3).unwrap();
        assert_eq!(split_step(&v, s_to_us(1.0), None, &SplitStepParams::default()), Obs::Seen(None));
    }

    #[test]
    fn walking_away_is_not_a_hop() {
        let s = scene(None, Some(0.9), false);
        let v = View::new(&s, 1, 0.3).unwrap();
        assert_eq!(split_step(&v, s_to_us(1.0), None, &SplitStepParams::default()), Obs::Seen(None));
    }

    #[test]
    fn occluded_is_unseen_not_absent() {
        let s = scene(Some(1.0), None, true);
        let v = View::new(&s, 1, 0.3).unwrap();
        assert_eq!(split_step(&v, s_to_us(1.0), None, &SplitStepParams::default()), Obs::Unseen(Unseen::LowConfidence));
    }

    #[test]
    fn split_then_immediate_move_keeps_split_and_first_step_after_landing() {
        // 0.9–1.1 s 墊步，1.12 s 立刻往後退（畫面上腳持續上升，比墊步還高）
        let s = scene(Some(1.0), Some(1.12), false);
        let v = View::new(&s, 1, 0.3).unwrap();
        let sp = split_step(&v, s_to_us(1.0), None, &SplitStepParams::default());
        let info = sp.get().flatten().expect("墊步後馬上移動，墊步不能漏掉");
        // 低機位的地面換算：畫面上 1 px 的上下≈ 5 cm 的前後，腳離地 10 px 看起來像往前 0.5 m
        let h: M3 = [[0.01, 0.0, -9.6], [0.0, -0.05, 35.0], [0.0, 0.0, 1.0]];
        // 沒有墊步資訊時，跳起的腳被當成移動 → 出發偏早
        let naive = first_step(&v, s_to_us(1.0), Some(&h), &FirstStepParams::default()).get().flatten().expect("有移動");
        let gated = first_step_after(&v, s_to_us(1.0), Some(&h), &FirstStepParams::default(), Some(&info)).get().flatten().expect("有移動");
        assert!(gated.court_units);
        assert!(gated.start_t >= info.landing_t, "出發不能早於墊步落地");
        assert!(gated.delay_s > 0.08 && gated.delay_s < 0.25, "出發延遲 {}", gated.delay_s);
        assert!(naive.start_t < info.landing_t, "（對照）不知道墊步時會誤判成在空中就出發：{}", naive.delay_s);
    }

    #[test]
    fn first_step_with_variable_frame_rate() {
        // 時間戳忽快忽慢（30/90 fps 交錯），出發延遲要跟固定幀率差不多
        let mut times = Vec::new();
        let mut t = 0.0f64;
        let mut k = 0;
        while t < 2.0 {
            times.push(s_to_us(t));
            t += if k % 3 == 0 { 1.0 / 30.0 } else { 1.0 / 90.0 };
            k += 1;
        }
        let mut s = PoseStore::new(1920, 1080, 60.0, times.clone());
        let tr = s.track_mut_or_insert(1);
        for (i, &tu) in times.iter().enumerate() {
            let tt = tu as f64 / 1e6;
            let fwd = if tt > 1.2 { ((tt - 1.2) * 120.0).min(60.0) } else { 0.0 };
            tr.set(i, Joint::LeftAnkle, 950.0, 700.0 - fwd, 0.9);
            tr.set(i, Joint::RightAnkle, 970.0, 700.0 - fwd, 0.9);
            tr.set_bbox_h(i, 200.0);
        }
        let v = View::new(&s, 1, 0.3).unwrap();
        let info = first_step(&v, s_to_us(1.0), None, &FirstStepParams::default()).get().flatten().expect("應該偵測到移動");
        assert!(info.delay_s > 0.15 && info.delay_s < 0.30, "delay {}", info.delay_s);
    }

    /// 雙腳在 (960, 700) 附近、身高 200 px 的人，前後位置（畫面上的 y 往上走）由 `off(t)` 決定；只錄到 `n` 幀。
    fn scene_path(n: usize, off: impl Fn(f64) -> f64) -> PoseStore {
        let fps = 60.0;
        let times: Vec<i64> = (0..n).map(|i| s_to_us(i as f64 / fps)).collect();
        let mut s = PoseStore::new(1920, 1080, fps, times);
        let tr = s.track_mut_or_insert(1);
        for i in 0..n {
            let y = 700.0 - off(i as f64 / fps);
            tr.set(i, Joint::LeftAnkle, 950.0, y, 0.9);
            tr.set(i, Joint::RightAnkle, 970.0, y, 0.9);
            tr.set_bbox_h(i, 200.0);
        }
        s
    }

    #[test]
    fn stance_still_moving_gives_no_first_step_number() {
        // 0.3–0.9 s 還在回位（上一拍的回位沒走完，約 1.5 倍身高每秒），1.0 s 對手擊球，1.3 s 才真的啟動。
        // 以前：參考位置落在回位路徑中間，「離參考位置 3 cm」回推一路退進回位，算出出發在擊球之前（延遲為負）。
        let s = scene_path(120, |t| (t - 0.3).clamp(0.0, 0.6) * 150.0 + (t - 1.3).clamp(0.0, 0.5) * 120.0);
        let v = View::new(&s, 1, 0.3).unwrap();
        let r = first_step(&v, s_to_us(1.0), None, &FirstStepParams::default());
        assert_eq!(r, Obs::Unseen(Unseen::Inconsistent), "站位還在動，不能硬給第一步的數字：{r:?}");
        // 對照：回位早就走完、站穩了，同樣的啟動照常量得出來
        let ok = scene_path(120, |t| (t - 0.0).clamp(0.0, 0.2) * 150.0 + (t - 1.3).clamp(0.0, 0.5) * 120.0);
        let v = View::new(&ok, 1, 0.3).unwrap();
        let info = first_step(&v, s_to_us(1.0), None, &FirstStepParams::default()).get().flatten().expect("站穩之後的啟動要量得出來");
        assert!(info.delay_s > 0.15 && info.delay_s < 0.35, "delay {}", info.delay_s);
    }

    #[test]
    fn data_ending_early_is_unseen_not_absent() {
        // 站著不動；錄影在對手擊球後 0.3 秒就停了：沒看到出發不等於沒有出發
        let cut = scene_path(78, |_| 0.0); // 到 1.28 s
        let v = View::new(&cut, 1, 0.3).unwrap();
        assert_eq!(first_step(&v, s_to_us(1.0), None, &FirstStepParams::default()), Obs::Unseen(Unseen::NoData));
        // 對照：看完整個觀察期都沒動，才算「沒有移動」
        let full = scene_path(120, |_| 0.0);
        let v = View::new(&full, 1, 0.3).unwrap();
        assert_eq!(first_step(&v, s_to_us(1.0), None, &FirstStepParams::default()), Obs::Seen(None));
    }

    #[test]
    fn first_step_delay_in_body_units() {
        let s = scene(None, Some(1.2), false);
        let v = View::new(&s, 1, 0.3).unwrap();
        let r = first_step(&v, s_to_us(1.0), None, &FirstStepParams::default());
        let info = r.get().flatten().expect("應該偵測到移動");
        assert!(!info.court_units);
        assert!(info.delay_s > 0.15 && info.delay_s < 0.30, "delay {}", info.delay_s);
    }
}
