//! 某一個人的骨架序列視圖。

use bm_core::math::{dist2, median, mid2, V2};
use bm_core::obs::{Obs, Unseen};
use bm_core::posestore::{PoseStore, TrackData};
use bm_core::skeleton::Joint;
use bm_core::time::TimeUs;
use std::ops::Range;

pub struct View<'a> {
    pub store: &'a PoseStore,
    pub track: &'a TrackData,
    pub conf_thr: f64,
}

impl<'a> View<'a> {
    pub fn new(store: &'a PoseStore, track_id: u32, conf_thr: f64) -> Option<Self> {
        store.track(track_id).map(|track| View { store, track, conf_thr })
    }

    pub fn n(&self) -> usize {
        self.store.n_frames()
    }

    pub fn t(&self, f: usize) -> TimeUs {
        self.store.times_us[f]
    }

    pub fn joint(&self, f: usize, j: Joint) -> Obs<V2> {
        self.track.joint(f, j, self.conf_thr)
    }

    pub fn mid(&self, f: usize, a: Joint, b: Joint) -> Obs<V2> {
        self.joint(f, a).zip(self.joint(f, b)).map(|(p, q)| mid2(p, q))
    }

    /// 身高（像素）：優先用框高；沒有框時用肩中點到踝中點 × 1.25。
    pub fn body_px(&self, f: usize) -> Obs<f64> {
        if let Obs::Seen(h) = self.track.bbox_h(f) {
            return Obs::Seen(h);
        }
        let sh = self.mid(f, Joint::LeftShoulder, Joint::RightShoulder);
        let an = self.mid(f, Joint::LeftAnkle, Joint::RightAnkle);
        match sh.zip(an) {
            Obs::Seen((a, b)) => Obs::Seen(dist2(a, b) * 1.25),
            Obs::Unseen(r) => Obs::Unseen(r),
        }
    }

    pub fn median_body_px(&self, range: Range<usize>) -> Option<f64> {
        let mut v: Vec<f64> = range.filter_map(|f| self.body_px(f).get()).filter(|h| *h > 1.0).collect();
        median(&mut v)
    }

    /// 這段時間裡大多數時候的「看不到」原因。
    pub fn dominant_unseen(&self, range: Range<usize>, joints: &[Joint]) -> Unseen {
        let obs: Vec<Obs<V2>> = range.flat_map(|f| joints.iter().map(move |j| (f, *j))).map(|(f, j)| self.joint(f, j)).collect();
        bm_core::obs::dominant_reason(obs.iter()).unwrap_or(Unseen::NoData)
    }
}
