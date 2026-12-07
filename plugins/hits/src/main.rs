//! 外掛：擊球事件。
//!
//! 有骨架時，只有聲音、沒有揮拍的候選一律排除（多半是隔壁場）。
//! 有聲音時，時間用聲音（約 1 ms）；沒有時用揮拍峰值（約 1 幀）。

use bm_core::court::Side;
use bm_core::files::{HitRec, HitsFile, IdentityFile, OnsetsFile, ReceiveRec, ReceivesFile};
use bm_core::math::median;
use bm_core::plugin::{plugin_main, read_json, write_json, Job, PluginResult};
use bm_core::posestore::PoseStore;
use bm_core::signal::kinds;
use bm_core::skeleton::Joint;
use bm_core::time::TimeUs;
use bm_kin::wrist::{speed_series, swing_peaks, SwingParams};
use bm_kin::View;
use std::collections::BTreeMap;

const CLUSTER_US: TimeUs = 80_000;
const MIN_GAP_US: TimeUs = 250_000;
const RALLY_GAP_US: TimeUs = 3_000_000;
/// 聲音帶路時，擊球者手腕速度的最低要求（身高／秒）；暫定
const GUIDED_MIN: f64 = 1.2;

/// 留不留這一拍。整場都沒有聲音時只能靠揮拍：過了揮拍門檻就算（信心照實偏低，0.35 起），
/// 不能再要求 0.5——那等於揮拍要到門檻的 1.4 倍，清球、挑球這類較輕的揮拍會整段消失。
fn keep_candidate(conf: f64, have_audio: bool, has_swing: bool) -> bool {
    conf >= 0.5 || (!have_audio && has_swing)
}

fn main() {
    plugin_main(run)
}

#[derive(Clone, Copy)]
enum Src {
    Audio(f64),
    Wrist(u32, f64),
}

/// 聲音時間 ta 前後，相對手腕速度最大的人：(峰值時間, 編號, 峰值)。
fn guided_best(guided: &[(u32, Vec<Option<f64>>)], store: &PoseStore, ta: TimeUs) -> Option<(TimeUs, u32, f64)> {
    guided
        .iter()
        .filter_map(|(id, sp)| {
            let r = store.frames_between(ta - 100_000, ta + 60_000);
            let (f_peak, peak) = r.filter_map(|f| sp.get(f).copied().flatten().map(|v| (f, v))).max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))?;
            Some((store.times_us[f_peak], *id, peak))
        })
        .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let store = PoseStore::read_from(&job.require_path(kinds::WRISTS2D)?).map_err(|e| format!("讀骨架檔失敗：{e}"))?;
    let onsets: Option<OnsetsFile> = job.input_path(kinds::AUDIO_ONSETS).map(|p| read_json(&p)).transpose()?;
    let ident: Option<IdentityFile> = job.input_path(kinds::IDENTITY).map(|p| read_json(&p)).transpose()?;

    let mut cands: Vec<(TimeUs, Src)> = Vec::new();
    let mut med_y: Vec<(u32, f64)> = Vec::new();
    let mut normalized = true;
    // 每個人的手腕速度（身高／秒；沒有身高時用自身速度的中位數＋MAD 正規化），給「聲音帶路」找擊球者用
    let mut guided: Vec<(u32, Vec<Option<f64>>)> = Vec::new();
    for tr in &store.tracks {
        let v = View { store: &store, track: tr, conf_thr: 0.3 };
        let speed = speed_series(&v);
        let body = v.median_body_px(0..store.n_frames());
        // 手腕相對於雙肩中點的速度：扣掉整個人移動、跳躍的部分，只留揮拍
        let n = store.n_frames();
        let rel = |f: usize, j: Joint| -> Option<[f64; 2]> {
            let w = v.joint(f, j).get()?;
            let s = v.mid(f, Joint::LeftShoulder, Joint::RightShoulder).get()?;
            Some([w[0] - s[0], w[1] - s[1]])
        };
        let raw: Vec<Option<f64>> = (0..n)
            .map(|f| {
                if f == 0 || f + 1 >= n {
                    return None;
                }
                let dt = (v.t(f + 1) - v.t(f - 1)) as f64 / 1e6;
                if dt <= 0.0 {
                    return None;
                }
                [Joint::LeftWrist, Joint::RightWrist]
                    .iter()
                    .filter_map(|j| Some(((rel(f + 1, *j)?[0] - rel(f - 1, *j)?[0]).hypot(rel(f + 1, *j)?[1] - rel(f - 1, *j)?[1])) / dt))
                    .reduce(f64::max)
                    .or_else(|| speed[f].get())
            })
            .collect();
        let norm: Vec<Option<f64>> = match body {
            Some(b) if b > 1.0 => raw.iter().map(|x| x.map(|s| s / b)).collect(),
            _ => {
                let vals: Vec<f64> = raw.iter().flatten().copied().collect();
                let med = median(&mut vals.clone()).unwrap_or(0.0);
                let mad = bm_core::math::mad(&vals, med).max(1e-6);
                raw.iter().map(|x| x.map(|s| (s - med) / (mad * 3.0))).collect()
            }
        };
        guided.push((tr.id, norm));
        let sp = swing_peaks(&v, &speed, &SwingParams { abs_thr_body_per_s: 3.5, ..Default::default() });
        normalized &= sp.body_normalized;
        for (t, s) in sp.peaks {
            cands.push((t, Src::Wrist(tr.id, s)));
        }
        let mut ys: Vec<f64> = (0..n)
            .filter_map(|f| v.joint(f, Joint::RightWrist).get().or_else(|| v.joint(f, Joint::LeftWrist).get()).map(|p| p[1]))
            .collect();
        if let Some(m) = median(&mut ys) {
            med_y.push((tr.id, m));
        }
    }
    // 半場：畫面裡越下面越近（同場人數的一半歸近端）
    med_y.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let n_near = med_y.len().div_ceil(2);
    let sides: BTreeMap<u32, Side> =
        med_y.iter().enumerate().map(|(i, (id, _))| (*id, if i < n_near { Side::Near } else { Side::Far })).collect();

    if let Some(o) = &onsets {
        cands.extend(o.onsets.iter().map(|x| (x.t_us, Src::Audio(x.strength))));
    }
    cands.sort_by_key(|c| c.0);
    let mut clusters: Vec<Vec<(TimeUs, Src)>> = Vec::new();
    for c in cands {
        match clusters.last_mut() {
            Some(cl) if c.0 - cl[0].0 <= CLUSTER_US => cl.push(c),
            _ => clusters.push(vec![c]),
        }
    }
    let pose_available = !store.tracks.is_empty();
    let have_audio = onsets.as_ref().is_some_and(|o| o.onsets.len() >= 5);
    let mut hits: Vec<HitRec> = Vec::new();
    let mut rejected = 0u32;
    for cl in clusters {
        let audio = cl
            .iter()
            .filter_map(|(t, s)| if let Src::Audio(x) = s { Some((*t, *x)) } else { None })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let wrist = cl
            .iter()
            .filter_map(|(t, s)| if let Src::Wrist(id, x) = s { Some((*t, *id, *x)) } else { None })
            .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
        // 只有聲音：在聲音前後找揮拍最明顯的人（門檻比單獨偵測揮拍低，因為時間已經由聲音給定）
        let wrist = match (audio, wrist) {
            (Some((ta, _)), None) if pose_available => {
                match guided_best(&guided, &store, ta) {
                    Some(b) if b.2 >= GUIDED_MIN => Some((b.0, b.1, 1.0)),
                    _ => {
                        rejected += 1;
                        continue;
                    }
                }
            }
            (None, None) => continue,
            (_, w) => w,
        };
        // 有聲音時，擊球者一律用「聲音前後相對手腕速度最大的人」重新判斷（比單看揮拍峰值穩）
        let wrist = match (audio, wrist) {
            (Some((ta, _)), Some(w)) => guided_best(&guided, &store, ta).filter(|b| b.2 >= GUIDED_MIN).map(|b| (w.0, b.1, w.2)).or(Some(w)),
            (_, w) => w,
        };
        // 整場有聲音、這一拍卻只有揮拍：要更明顯的揮拍才算（避免收拍、移動被當成擊球）
        if audio.is_none() && have_audio && wrist.is_some_and(|w| w.2 < 2.0) {
            continue;
        }
        let c_a = if audio.is_some() { 0.6 } else { 0.0 };
        let c_w = wrist.map_or(0.0, |w| 0.35 + 0.35 * (w.2 - 1.0).clamp(0.0, 1.0));
        let conf = 1.0 - (1.0 - c_a) * (1.0 - c_w);
        if !keep_candidate(conf, have_audio, wrist.is_some()) {
            continue;
        }
        let t = audio.map(|a| a.0).or(wrist.map(|w| w.0)).unwrap_or(0);
        hits.push(HitRec { t_us: t, hitter: wrist.map(|w| w.1), conf, audio: audio.is_some(), wrist: wrist.is_some(), suspicious: false });
    }
    // 太接近的兩拍只留信心高的
    let mut dedup: Vec<HitRec> = Vec::new();
    for h in hits {
        match dedup.last_mut() {
            Some(last) if h.t_us - last.t_us < MIN_GAP_US => {
                if h.conf > last.conf {
                    *last = h;
                }
            }
            _ => dedup.push(h),
        }
    }
    let mut hits = dedup;
    // 同一回合裡連續兩拍在同一半場：可疑（單打不該發生；雙打可能是搭檔連續處理，仍標出）
    for i in 1..hits.len() {
        let (a, b) = (&hits[i - 1], &hits[i]);
        if b.t_us - a.t_us <= RALLY_GAP_US {
            let sa = a.hitter.and_then(|x| sides.get(&x));
            let sb = b.hitter.and_then(|x| sides.get(&x));
            if sa.is_some() && sa == sb {
                let k = if a.conf < b.conf { i - 1 } else { i };
                hits[k].suspicious = true;
            }
        }
    }
    let n_both = hits.iter().filter(|h| h.audio && h.wrist).count();
    let mean_conf = if hits.is_empty() { 0.0 } else { hits.iter().map(|h| h.conf).sum::<f64>() / hits.len() as f64 };
    let sides_out: BTreeMap<String, Side> = sides.iter().map(|(k, v)| (k.to_string(), *v)).collect();
    write_json(&job.out("hits.json"), &HitsFile { hits: hits.clone(), rejected_audio_only: rejected, sides: sides_out })?;
    let mut res = PluginResult::ok().produce(kinds::HITS, "hits.json", mean_conf, 1.0, hits.len() as u64).message(format!(
        "擊球 {} 次（聲音＋揮拍 {}、只有揮拍 {}）；排除 {} 個只有聲音的候選（多半是隔壁場）",
        hits.len(),
        n_both,
        hits.len() - n_both,
        rejected
    ));
    if !normalized {
        res = res.message("部分球員沒有身高資訊，揮拍門檻改用自適應（只有手腕資料時）");
    }

    if let Some(id) = ident {
        let me = id.me;
        if store.track(me).is_none() {
            return Ok(res.message(format!("指定的編號 {me} 不在骨架資料裡，無法切出接球段落")));
        }
        let my_side = sides.get(&me).copied();
        let mut recs = Vec::new();
        for (i, h) in hits.iter().enumerate() {
            let Some(hitter) = h.hitter else { continue };
            if hitter == me || h.suspicious {
                continue;
            }
            if let (Some(ms), Some(hs)) = (my_side, sides.get(&hitter)) {
                if ms == *hs {
                    continue; // 搭檔（雙打）
                }
            }
            let next = hits.get(i + 1).filter(|n| n.t_us - h.t_us <= RALLY_GAP_US);
            let my_hit_t = next.filter(|n| n.hitter == Some(me)).map(|n| n.t_us);
            recs.push(ReceiveRec { idx: recs.len() as u32, opp_hit_t: h.t_us, my_hit_t });
        }
        let n = recs.len() as u64;
        write_json(&job.out("receives.json"), &ReceivesFile { me, receives: recs })?;
        res = res.produce(kinds::RECEIVES, "receives.json", mean_conf, 1.0, n).message(format!("切出 {n} 次接球（對手出手 → 你）"));
    } else {
        res = res.message("沒有指定哪個是你，所以沒有切接球段落（建立專案時加 --me <編號>）");
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    #[test]
    fn without_any_sound_a_swing_over_the_threshold_counts() {
        // 揮拍剛過門檻（強度 1.0 → 信心 0.35）：整場沒聲音時要留下
        assert!(super::keep_candidate(0.35, false, true));
        // 整場有聲音、這一拍卻沒有：照舊要更明顯的揮拍
        assert!(!super::keep_candidate(0.35, true, true));
        // 沒有揮拍、只有聲音也不夠 0.5（例如隔壁場）：不留
        assert!(!super::keep_candidate(0.0, false, false));
        assert!(super::keep_candidate(0.6, true, false));
    }
}
