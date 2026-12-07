//! 標準骨架（21 點，含腳跟、大腳趾）與常見姿態模型的對照。

use crate::math::V2;
use crate::obs::{Obs, Unseen};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Joint {
    Nose,
    LeftEye,
    RightEye,
    LeftEar,
    RightEar,
    LeftShoulder,
    RightShoulder,
    LeftElbow,
    RightElbow,
    LeftWrist,
    RightWrist,
    LeftHip,
    RightHip,
    LeftKnee,
    RightKnee,
    LeftAnkle,
    RightAnkle,
    LeftHeel,
    RightHeel,
    LeftBigToe,
    RightBigToe,
}

pub const JOINT_COUNT: usize = 21;

pub const ALL_JOINTS: [Joint; JOINT_COUNT] = [
    Joint::Nose,
    Joint::LeftEye,
    Joint::RightEye,
    Joint::LeftEar,
    Joint::RightEar,
    Joint::LeftShoulder,
    Joint::RightShoulder,
    Joint::LeftElbow,
    Joint::RightElbow,
    Joint::LeftWrist,
    Joint::RightWrist,
    Joint::LeftHip,
    Joint::RightHip,
    Joint::LeftKnee,
    Joint::RightKnee,
    Joint::LeftAnkle,
    Joint::RightAnkle,
    Joint::LeftHeel,
    Joint::RightHeel,
    Joint::LeftBigToe,
    Joint::RightBigToe,
];

/// 下半身的點（步法分析需要）。
pub const LOWER_BODY: [Joint; 6] =
    [Joint::LeftHip, Joint::RightHip, Joint::LeftKnee, Joint::RightKnee, Joint::LeftAnkle, Joint::RightAnkle];

impl Joint {
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Joint::Nose => "nose",
            Joint::LeftEye => "left_eye",
            Joint::RightEye => "right_eye",
            Joint::LeftEar => "left_ear",
            Joint::RightEar => "right_ear",
            Joint::LeftShoulder => "left_shoulder",
            Joint::RightShoulder => "right_shoulder",
            Joint::LeftElbow => "left_elbow",
            Joint::RightElbow => "right_elbow",
            Joint::LeftWrist => "left_wrist",
            Joint::RightWrist => "right_wrist",
            Joint::LeftHip => "left_hip",
            Joint::RightHip => "right_hip",
            Joint::LeftKnee => "left_knee",
            Joint::RightKnee => "right_knee",
            Joint::LeftAnkle => "left_ankle",
            Joint::RightAnkle => "right_ankle",
            Joint::LeftHeel => "left_heel",
            Joint::RightHeel => "right_heel",
            Joint::LeftBigToe => "left_big_toe",
            Joint::RightBigToe => "right_big_toe",
        }
    }

    /// 依名稱找關節；接受少數常見別名（例：`left_hand` → 左手腕）。
    pub fn from_name(s: &str) -> Option<Joint> {
        let s = s.trim().to_ascii_lowercase();
        let alias = match s.as_str() {
            "left_hand" => "left_wrist",
            "right_hand" => "right_wrist",
            other => other,
        };
        ALL_JOINTS.iter().copied().find(|j| j.name() == alias)
    }

    pub fn is_lower_body(self) -> bool {
        self.index() >= Joint::LeftHip.index()
    }
}

/// 姿態模型的關鍵點排列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// COCO 17 點（RTMPose body、YOLO pose）
    Coco17,
    /// Halpe 26 點（含腳；RTMPose BodyWithFeet）
    Halpe26,
    /// COCO-WholeBody 133 點（只取身體與腳）
    CocoWholeBody133,
    /// MediaPipe BlazePose 33 點（含腳跟、腳尖）
    BlazePose33,
}

impl Layout {
    pub fn from_name(s: &str) -> Option<Layout> {
        match s.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "coco17" | "coco_17" | "coco" => Some(Layout::Coco17),
            "halpe26" | "halpe_26" | "halpe" => Some(Layout::Halpe26),
            "coco_wholebody133" | "wholebody133" | "wholebody" | "coco_wholebody" => Some(Layout::CocoWholeBody133),
            "blazepose33" | "blazepose" | "mediapipe33" => Some(Layout::BlazePose33),
            _ => None,
        }
    }

    pub fn n_points(self) -> usize {
        match self {
            Layout::Coco17 => 17,
            Layout::Halpe26 => 26,
            Layout::CocoWholeBody133 => 133,
            Layout::BlazePose33 => 33,
        }
    }

    /// 這個排列裡某個標準關節的索引；沒有這個點時回傳 `None`（例：COCO 17 沒有腳跟）。
    pub fn source_index(self, j: Joint) -> Option<usize> {
        if self == Layout::BlazePose33 {
            const MAP: [usize; JOINT_COUNT] = [0, 2, 5, 7, 8, 11, 12, 13, 14, 15, 16, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32];
            return Some(MAP[j.index()]);
        }
        let i = j.index();
        if i <= Joint::RightAnkle.index() {
            return Some(i); // 前 17 點三種排列都一樣
        }
        match (self, j) {
            (Layout::Coco17, _) => None,
            (Layout::Halpe26, Joint::LeftBigToe) => Some(20),
            (Layout::Halpe26, Joint::RightBigToe) => Some(21),
            (Layout::Halpe26, Joint::LeftHeel) => Some(24),
            (Layout::Halpe26, Joint::RightHeel) => Some(25),
            (Layout::CocoWholeBody133, Joint::LeftBigToe) => Some(17),
            (Layout::CocoWholeBody133, Joint::LeftHeel) => Some(19),
            (Layout::CocoWholeBody133, Joint::RightBigToe) => Some(20),
            (Layout::CocoWholeBody133, Joint::RightHeel) => Some(22),
            _ => None,
        }
    }
}

/// 一個人在一幀的 2D 姿態。
pub type Pose2 = [Obs<V2>; JOINT_COUNT];

pub fn unseen_pose(r: Unseen) -> Pose2 {
    [Obs::Unseen(r); JOINT_COUNT]
}

/// 把模型輸出的關鍵點（x, y, 信心）轉成標準骨架。信心低於門檻的點記為「看不到」。
pub fn map_keypoints(layout: Layout, kpts: &[[f64; 3]], conf_thr: f64) -> Pose2 {
    let mut pose = unseen_pose(Unseen::NoData);
    for j in ALL_JOINTS {
        if let Some(src) = layout.source_index(j) {
            if let Some(k) = kpts.get(src) {
                pose[j.index()] = keypoint_obs(*k, conf_thr);
            }
        }
    }
    pose
}

/// 只有部分具名關節的來源（例：只輸出雙手的工具）。
pub fn map_named(named: &BTreeMap<String, [f64; 3]>, conf_thr: f64) -> Pose2 {
    let mut pose = unseen_pose(Unseen::NoData);
    for (name, k) in named {
        if let Some(j) = Joint::from_name(name) {
            pose[j.index()] = keypoint_obs(*k, conf_thr);
        }
    }
    pose
}

fn keypoint_obs(k: [f64; 3], conf_thr: f64) -> Obs<V2> {
    if !k[0].is_finite() || !k[1].is_finite() {
        Obs::Unseen(Unseen::NoData)
    } else if k[2] < conf_thr {
        Obs::Unseen(Unseen::LowConfidence)
    } else {
        Obs::Seen([k[0], k[1]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halpe_feet_mapping() {
        let mut k = vec![[0.0, 0.0, 0.0]; 26];
        k[24] = [10.0, 20.0, 0.9];
        let pose = map_keypoints(Layout::Halpe26, &k, 0.3);
        assert_eq!(pose[Joint::LeftHeel.index()], Obs::Seen([10.0, 20.0]));
        assert_eq!(pose[Joint::Nose.index()], Obs::Unseen(Unseen::LowConfidence));
    }

    #[test]
    fn coco_has_no_heels() {
        let k = vec![[1.0, 1.0, 0.9]; 17];
        let pose = map_keypoints(Layout::Coco17, &k, 0.3);
        assert_eq!(pose[Joint::RightHeel.index()], Obs::Unseen(Unseen::NoData));
        assert!(pose[Joint::RightAnkle.index()].is_seen());
    }

    #[test]
    fn names_roundtrip() {
        for j in ALL_JOINTS {
            assert_eq!(Joint::from_name(j.name()), Some(j));
        }
        assert_eq!(Joint::from_name("right_hand"), Some(Joint::RightWrist));
    }
}
