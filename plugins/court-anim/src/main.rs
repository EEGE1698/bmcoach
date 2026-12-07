//! 外掛：球場骨架動畫資料（介面重播用）。
//!
//! 只整理資料，不畫圖：介面用 canvas 畫。檔案大小有上限：整段時間軸最多約兩萬幀，
//! 超過就降低幀率；每次接球另外存原始幀率的細節片段（只有你）。

use bm_core::contract::Outcome;
use bm_core::files::{CourtMapFile, FirstStepsFile, HitsFile, IdentityFile, OutcomesFile, ReceivesFile, SplitStepsFile};
use bm_core::math::{apply_h, M3, V2};
use bm_core::obs::Obs;
use bm_core::plugin::{plugin_main, read_json, write_json_compact, Job, PluginResult};
use bm_core::posestore::{PoseStore, TrackData};
use bm_core::signal::kinds;
use bm_core::skeleton::{Joint, ALL_JOINTS};
use bm_core::time::TimeUs;
use serde_json::{json, Value};

const CONF: f64 = 0.3;
const MAX_FRAMES: f64 = 20_000.0;
const CLIP_BEFORE_US: TimeUs = 800_000;
const CLIP_AFTER_US: TimeUs = 1_400_000;

fn main() {
    plugin_main(run)
}

fn r1(x: f64) -> Value {
    json!((x * 10.0).round() / 10.0)
}

fn r3(x: f64) -> Value {
    json!((x * 1000.0).round() / 1000.0)
}

/// 一幀的骨架：21 點 × (x, y)，看不到的點為 null；整幀都看不到時回傳 null。
fn skel(t: &TrackData, f: usize) -> Value {
    let mut v = Vec::with_capacity(42);
    let mut any = false;
    for j in ALL_JOINTS {
        match t.joint(f, j, CONF) {
            Obs::Seen(p) => {
                any = true;
                v.push(r1(p[0]));
                v.push(r1(p[1]));
            }
            Obs::Unseen(_) => {
                v.push(Value::Null);
                v.push(Value::Null);
            }
        }
    }
    if any {
        Value::Array(v)
    } else {
        Value::Null
    }
}

/// 雙腳在球場上的位置（腳踝中點；只看到一腳就用那一腳）。
fn feet(t: &TrackData, f: usize, h: &M3) -> Option<V2> {
    let l = t.joint(f, Joint::LeftAnkle, CONF).seen().copied();
    let r = t.joint(f, Joint::RightAnkle, CONF).seen().copied();
    let p = match (l, r) {
        (Some(a), Some(b)) => [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0],
        (Some(a), None) | (None, Some(a)) => a,
        (None, None) => return None,
    };
    apply_h(h, p)
}

/// 一隻腳在球場上的位置與朝向：[x, y, 朝向（弧度，腳跟→腳尖）]。
/// 看得到腳跟與腳尖：位置取兩者中點、朝向照實算；只看得到腳踝：位置用腳踝、朝向是 null（不猜）。
fn foot(t: &TrackData, f: usize, h: &M3, ankle: Joint, heel: Joint, toe: Joint) -> Value {
    let on_court = |j: Joint| t.joint(f, j, CONF).seen().copied().and_then(|p| apply_h(h, p));
    match (on_court(heel), on_court(toe)) {
        (Some(a), Some(b)) if ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt() > 0.03 => {
            json!([r2((a[0] + b[0]) / 2.0), r2((a[1] + b[1]) / 2.0), r2((b[1] - a[1]).atan2(b[0] - a[0]))])
        }
        _ => match on_court(ankle) {
            Some(p) => json!([r2(p[0]), r2(p[1]), Value::Null]),
            None => Value::Null,
        },
    }
}

fn r2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn opt_t(t: Option<TimeUs>) -> Value {
    t.map(|x| json!(x)).unwrap_or(Value::Null)
}

fn run(job: &Job) -> Result<PluginResult, String> {
    let store = PoseStore::read_from(&job.require_path(kinds::POSE2D)?).map_err(|e| format!("讀骨架檔失敗：{e}"))?;
    let cmap: CourtMapFile = read_json(&job.require_path(kinds::COURT_MAP)?)?;
    let opt = |k: &str| job.input_path(k);
    let hits: Option<HitsFile> = opt(kinds::HITS).map(|p| read_json(&p)).transpose()?;
    let rec: Option<ReceivesFile> = opt(kinds::RECEIVES).map(|p| read_json(&p)).transpose()?;
    let ss: Option<SplitStepsFile> = opt(kinds::SPLIT_STEPS).map(|p| read_json(&p)).transpose()?;
    let fs: Option<FirstStepsFile> = opt(kinds::FIRST_STEPS).map(|p| read_json(&p)).transpose()?;
    let oc: Option<OutcomesFile> = opt(kinds::OUTCOMES).map(|p| read_json(&p)).transpose()?;
    let ident: Option<IdentityFile> = opt(kinds::IDENTITY).map(|p| read_json(&p)).transpose()?;
    let me = rec.as_ref().map(|r| r.me).or(ident.map(|i| i.me));

    let n = store.n_frames();
    if n == 0 {
        return Err("骨架資料沒有任何幀".into());
    }
    let dur_s = (store.times_us[n - 1] - store.times_us[0]) as f64 / 1e6;
    let fps_in = if store.fps > 0.0 { store.fps } else { 30.0 };
    let fps_out = fps_in.min(30.0).min(MAX_FRAMES / dur_s.max(1.0)).max(1.0);
    let step = (fps_in / fps_out).round().max(1.0) as usize;
    let frames: Vec<usize> = (0..n).step_by(step).collect();
    let h = cmap.h_image_to_court;

    let mut track_ids: Vec<u32> = store.tracks.iter().map(|t| t.id).collect();
    track_ids.sort();
    let mut skel_map = serde_json::Map::new();
    let mut court_map = serde_json::Map::new();
    let mut feet_map = serde_json::Map::new();
    for t in &store.tracks {
        let sk: Vec<Value> = frames.iter().map(|&f| skel(t, f)).collect();
        let ct: Vec<Value> = frames
            .iter()
            .map(|&f| feet(t, f, &h).map(|p| json!([r3(p[0]), r3(p[1])])).unwrap_or(Value::Null))
            .collect();
        // 兩隻腳各自的位置與朝向（俯視圖畫鞋印、看步伐用）；兩腳都看不到的幀是 null
        let ft: Vec<Value> = frames
            .iter()
            .map(|&f| {
                let l = foot(t, f, &h, Joint::LeftAnkle, Joint::LeftHeel, Joint::LeftBigToe);
                let r = foot(t, f, &h, Joint::RightAnkle, Joint::RightHeel, Joint::RightBigToe);
                if l.is_null() && r.is_null() { Value::Null } else { json!([l, r]) }
            })
            .collect();
        skel_map.insert(t.id.to_string(), Value::Array(sk));
        court_map.insert(t.id.to_string(), Value::Array(ct));
        feet_map.insert(t.id.to_string(), Value::Array(ft));
    }
    let t_us: Vec<Value> = frames.iter().map(|&f| json!(store.times_us[f])).collect();

    // 每次接球：結果、墊步、第一步、細節片段
    let mut reps = Vec::new();
    if let (Some(rec), Some(me)) = (&rec, me) {
        let me_track = store.track(me);
        for r in &rec.receives {
            let split = ss.as_ref().and_then(|s| s.items.iter().find(|x| x.idx == r.idx)).map(|x| x.split);
            let first = fs.as_ref().and_then(|s| s.items.iter().find(|x| x.idx == r.idx)).map(|x| x.first);
            // 結果標註只對到「你這一拍」；沒有你的擊球時間就不猜（以前用「對手擊球 + 1 秒」會對錯球）
            let outcome = r.my_hit_t.and_then(|anchor| {
                oc.as_ref().and_then(|o| {
                    o.labels.iter().filter(|l| l.track == me && (l.t_us - anchor).abs() <= 600_000).min_by_key(|l| (l.t_us - anchor).abs()).map(|l| l.outcome)
                })
            });
            // 這一球是誰打過來的（雙打時不一定是「另一個人」）
            let opp_hitter = hits.as_ref().and_then(|h| {
                h.hits.iter().filter(|x| (x.t_us - r.opp_hit_t).abs() <= 50_000).min_by_key(|x| (x.t_us - r.opp_hit_t).abs()).map(|x| x.hitter)
            });
            let (split_v, split_land) = match split {
                Some(Obs::Seen(Some(i))) => (json!(true), json!(i.landing_t)),
                Some(Obs::Seen(None)) => (json!(false), Value::Null),
                _ => (Value::Null, Value::Null),
            };
            let (first_t, first_delay) = match first {
                Some(Obs::Seen(Some(i))) => (json!(i.start_t), r3(i.delay_s)),
                _ => (Value::Null, Value::Null),
            };
            let clip = me_track.map(|t| {
                let range = store.frames_between(r.opp_hit_t - CLIP_BEFORE_US, r.opp_hit_t + CLIP_AFTER_US);
                let tt: Vec<Value> = range.clone().map(|f| json!(store.times_us[f] - r.opp_hit_t)).collect();
                let sk: Vec<Value> = range.map(|f| skel(t, f)).collect();
                json!({ "t_rel_us": tt, "skel": sk })
            });
            reps.push(json!({
                "idx": r.idx,
                "opp_hit_t": r.opp_hit_t,
                "opp_hitter": opp_hitter,
                "my_hit_t": opt_t(r.my_hit_t),
                "outcome": match outcome { Some(Outcome::Good) => json!("good"), Some(Outcome::Bad) => json!("bad"), None => Value::Null },
                "split": split_v,
                "split_land_t": split_land,
                "first_t": first_t,
                "first_delay_s": first_delay,
                "clip": clip.unwrap_or(Value::Null),
            }));
        }
    }
    let roles = roles_of(me, &track_ids, hits.as_ref().map(|h| &h.sides));
    let hit_list: Vec<Value> = hits
        .as_ref()
        .map(|h| h.hits.iter().map(|x| json!({ "t_us": x.t_us, "track": x.hitter, "conf": r3(x.conf) })).collect())
        .unwrap_or_default();

    let out = json!({
        "schema": "bmcoach.anim/1",
        "width": store.width,
        "height": store.height,
        "fps": (fps_in / step as f64),
        "joints": ALL_JOINTS.iter().map(|j| j.name()).collect::<Vec<_>>(),
        "h_court_to_image": cmap.h_court_to_image,
        "me": me,
        "roles": roles,
        "tracks": track_ids,
        "t_us": t_us,
        "skel": skel_map,
        "court": court_map,
        "feet": feet_map,
        "hits": hit_list,
        "reps": reps,
    });
    write_json_compact(&job.out("court_anim.json"), &out)?;
    let n_reps = out["reps"].as_array().map(|a| a.len()).unwrap_or(0);
    let mut res = PluginResult::ok()
        .produce(kinds::COURT_ANIM, "court_anim.json", 1.0, 1.0, frames.len() as u64)
        .message(format!("重播 {} 幀（{:.0} fps）、{} 人、{} 次接球的細節片段", frames.len(), fps_in / step as f64, track_ids.len(), n_reps));
    if me.is_none() {
        res = res.message("還沒指定哪個是你，細節片段先略過");
    }
    Ok(res)
}

/// 每個人的角色：你、隊友（同半場）、對手（另一個半場）；不知道半場的列為「其他」。
fn roles_of(me: Option<u32>, track_ids: &[u32], sides: Option<&std::collections::BTreeMap<String, bm_core::court::Side>>) -> serde_json::Map<String, Value> {
    let mut roles = serde_json::Map::new();
    if let (Some(me), Some(sides)) = (me, sides) {
        let my_side = sides.get(&me.to_string()).copied();
        for id in track_ids {
            let role = if *id == me {
                "me"
            } else {
                match (my_side, sides.get(&id.to_string()).copied()) {
                    (Some(a), Some(b)) if a == b => "partner",
                    (Some(_), Some(_)) => "opponent",
                    _ => "other",
                }
            };
            roles.insert(id.to_string(), json!(role));
        }
    }
    roles
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_foot_gets_position_and_heading_only_when_heel_and_toe_are_seen() {
        use bm_core::posestore::TrackData;
        use bm_core::skeleton::Joint;
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut tr = TrackData::new(1, 2);
        tr.set(0, Joint::LeftHeel, 1.0, 2.0, 0.9);
        tr.set(0, Joint::LeftBigToe, 1.0, 2.26, 0.9);
        tr.set(0, Joint::LeftAnkle, 1.0, 2.05, 0.9);
        tr.set(1, Joint::LeftAnkle, 3.0, 4.0, 0.9);
        let a = super::foot(&tr, 0, &id, Joint::LeftAnkle, Joint::LeftHeel, Joint::LeftBigToe);
        assert_eq!(a, serde_json::json!([1.0, 2.13, 1.57]), "腳跟→腳尖朝 +y");
        let b = super::foot(&tr, 1, &id, Joint::LeftAnkle, Joint::LeftHeel, Joint::LeftBigToe);
        assert_eq!(b, serde_json::json!([3.0, 4.0, null]), "只有腳踝：有位置、不猜朝向");
        assert!(super::foot(&tr, 1, &id, Joint::RightAnkle, Joint::RightHeel, Joint::RightBigToe).is_null());
    }

    use super::*;
    use bm_core::court::Side;

    #[test]
    fn doubles_partner_is_not_opponent() {
        let sides: std::collections::BTreeMap<String, Side> =
            [("1", Side::Near), ("2", Side::Near), ("3", Side::Far), ("4", Side::Far)].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        let r = roles_of(Some(1), &[1, 2, 3, 4], Some(&sides));
        assert_eq!(r["1"], "me");
        assert_eq!(r["2"], "partner", "雙打同半場的是隊友");
        assert_eq!(r["3"], "opponent");
        assert_eq!(r["4"], "opponent");
        let r = roles_of(Some(1), &[1, 2, 5], Some(&sides));
        assert_eq!(r["5"], "other", "不知道在哪個半場的不要猜");
    }
}
