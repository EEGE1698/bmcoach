//! 球場座標與區域。
//!
//! 座標系：原點在球場中心的地面；x 向右（從主機位看過去）、y 往遠端、z 向上；單位公尺。
//! 這是右手座標系。尺寸依 BWF 球場規格；線寬 40 mm 算在它所圍的區域內（Law 1.3）。

use crate::math::{V2, V3};
use serde::{Deserialize, Serialize};

pub const LENGTH: f64 = 13.40;
pub const WIDTH_DOUBLES: f64 = 6.10;
pub const WIDTH_SINGLES: f64 = 5.18;
pub const SHORT_SERVICE_FROM_NET: f64 = 1.98;
pub const LONG_SERVICE_DOUBLES_FROM_BACK: f64 = 0.76;
pub const NET_HEIGHT_CENTER: f64 = 1.524;
pub const NET_HEIGHT_POST: f64 = 1.55;

pub const HALF_LENGTH: f64 = LENGTH / 2.0;
pub const HALF_WIDTH: f64 = WIDTH_DOUBLES / 2.0;
pub const HALF_WIDTH_SINGLES: f64 = WIDTH_SINGLES / 2.0;

/// 球場上可用來標定的已知點。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CourtPoint {
    NearLeft,
    NearRight,
    FarRight,
    FarLeft,
    NearShortServiceLeft,
    NearShortServiceRight,
    FarShortServiceLeft,
    FarShortServiceRight,
    NearLongServiceLeft,
    NearLongServiceRight,
    FarLongServiceLeft,
    FarLongServiceRight,
    NetLeftPostBase,
    NetRightPostBase,
    NetLeftPostTop,
    NetRightPostTop,
}

/// 四個外角的固定順序（感知合約與外掛都照這個順序）。
pub const CORNER_ORDER: [CourtPoint; 4] =
    [CourtPoint::NearLeft, CourtPoint::NearRight, CourtPoint::FarRight, CourtPoint::FarLeft];

impl CourtPoint {
    pub fn name(self) -> &'static str {
        match self {
            CourtPoint::NearLeft => "near_left",
            CourtPoint::NearRight => "near_right",
            CourtPoint::FarRight => "far_right",
            CourtPoint::FarLeft => "far_left",
            CourtPoint::NearShortServiceLeft => "near_short_service_left",
            CourtPoint::NearShortServiceRight => "near_short_service_right",
            CourtPoint::FarShortServiceLeft => "far_short_service_left",
            CourtPoint::FarShortServiceRight => "far_short_service_right",
            CourtPoint::NearLongServiceLeft => "near_long_service_left",
            CourtPoint::NearLongServiceRight => "near_long_service_right",
            CourtPoint::FarLongServiceLeft => "far_long_service_left",
            CourtPoint::FarLongServiceRight => "far_long_service_right",
            CourtPoint::NetLeftPostBase => "net_left_post_base",
            CourtPoint::NetRightPostBase => "net_right_post_base",
            CourtPoint::NetLeftPostTop => "net_left_post_top",
            CourtPoint::NetRightPostTop => "net_right_post_top",
        }
    }

    pub fn from_name(s: &str) -> Option<CourtPoint> {
        ALL_POINTS.iter().copied().find(|p| p.name() == s)
    }

    /// 這個點在球場座標系的位置。
    pub fn position(self) -> V3 {
        let (hw, hl) = (HALF_WIDTH, HALF_LENGTH);
        let ss = SHORT_SERVICE_FROM_NET;
        let ls = HALF_LENGTH - LONG_SERVICE_DOUBLES_FROM_BACK;
        match self {
            CourtPoint::NearLeft => [-hw, -hl, 0.0],
            CourtPoint::NearRight => [hw, -hl, 0.0],
            CourtPoint::FarRight => [hw, hl, 0.0],
            CourtPoint::FarLeft => [-hw, hl, 0.0],
            CourtPoint::NearShortServiceLeft => [-hw, -ss, 0.0],
            CourtPoint::NearShortServiceRight => [hw, -ss, 0.0],
            CourtPoint::FarShortServiceLeft => [-hw, ss, 0.0],
            CourtPoint::FarShortServiceRight => [hw, ss, 0.0],
            CourtPoint::NearLongServiceLeft => [-hw, -ls, 0.0],
            CourtPoint::NearLongServiceRight => [hw, -ls, 0.0],
            CourtPoint::FarLongServiceLeft => [-hw, ls, 0.0],
            CourtPoint::FarLongServiceRight => [hw, ls, 0.0],
            CourtPoint::NetLeftPostBase => [-hw, 0.0, 0.0],
            CourtPoint::NetRightPostBase => [hw, 0.0, 0.0],
            CourtPoint::NetLeftPostTop => [-hw, 0.0, NET_HEIGHT_POST],
            CourtPoint::NetRightPostTop => [hw, 0.0, NET_HEIGHT_POST],
        }
    }

    pub fn on_floor(self) -> bool {
        self.position()[2] == 0.0
    }
}

pub const ALL_POINTS: [CourtPoint; 16] = [
    CourtPoint::NearLeft,
    CourtPoint::NearRight,
    CourtPoint::FarRight,
    CourtPoint::FarLeft,
    CourtPoint::NearShortServiceLeft,
    CourtPoint::NearShortServiceRight,
    CourtPoint::FarShortServiceLeft,
    CourtPoint::FarShortServiceRight,
    CourtPoint::NearLongServiceLeft,
    CourtPoint::NearLongServiceRight,
    CourtPoint::FarLongServiceLeft,
    CourtPoint::FarLongServiceRight,
    CourtPoint::NetLeftPostBase,
    CourtPoint::NetRightPostBase,
    CourtPoint::NetLeftPostTop,
    CourtPoint::NetRightPostTop,
];

/// Good-Badminton 的球場座標（原點在畫面左上角＝遠端左角，x 向右 0–6.1、y 向下 0–13.4）→ 本系統座標。
pub fn from_good_badminton(p: V2) -> V2 {
    [p[0] - HALF_WIDTH, HALF_LENGTH - p[1]]
}

/// 球員在哪個半場。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Near,
    Far,
}

impl Side {
    pub fn of_y(y: f64) -> Side {
        if y < 0.0 {
            Side::Near
        } else {
            Side::Far
        }
    }
    pub fn opposite(self) -> Side {
        match self {
            Side::Near => Side::Far,
            Side::Far => Side::Near,
        }
    }
    pub fn label_zh(self) -> &'static str {
        match self {
            Side::Near => "近端",
            Side::Far => "遠端",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Handedness {
    #[default]
    Right,
    Left,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    Front,
    Mid,
    Rear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lateral {
    Forehand,
    Backhand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Zone {
    pub depth: Depth,
    pub lateral: Lateral,
}

impl Zone {
    pub fn label_zh(&self) -> String {
        let l = match self.lateral {
            Lateral::Forehand => "正手",
            Lateral::Backhand => "反手",
        };
        let d = match self.depth {
            Depth::Front => "網前",
            Depth::Mid => "中場",
            Depth::Rear => "後場",
        };
        format!("{l}{d}")
    }
}

/// 前場與後場的分界（離網距離，公尺）。暫定值，之後可由基準庫校正。
pub const FRONT_MAX_FROM_NET: f64 = 2.30;
pub const REAR_MIN_FROM_NET: f64 = 4.70;

/// 依球員在球場上的位置、所在半場、慣用手判斷區域。
pub fn zone_of(pos: V2, side: Side, hand: Handedness) -> Zone {
    let d = pos[1].abs();
    let depth = if d <= FRONT_MAX_FROM_NET {
        Depth::Front
    } else if d >= REAR_MIN_FROM_NET {
        Depth::Rear
    } else {
        Depth::Mid
    };
    // 近端球員面向 +y，右手邊是 +x；遠端球員面向 −y，右手邊是 −x。
    let on_right = match side {
        Side::Near => pos[0] > 0.0,
        Side::Far => pos[0] < 0.0,
    };
    let forehand = match hand {
        Handedness::Right => on_right,
        Handedness::Left => !on_right,
    };
    Zone { depth, lateral: if forehand { Lateral::Forehand } else { Lateral::Backhand } }
}

/// 畫面上四個球場角（近左、近右、遠右、遠左；像素、y 向下）的順序檢查。
/// 正確順序繞一圈的有號面積是負的；左右對調會變正（之後所有左右判斷都會鏡射），交叉（蝴蝶結）則不是凸四邊形。
/// 回傳錯誤說明；`None`＝沒問題。
pub fn corner_order_problem(c: &[[f64; 2]; 4]) -> Option<String> {
    if c.iter().flatten().any(|v| !v.is_finite()) {
        return Some("角點座標不合理".into());
    }
    let area2: f64 = (0..4).map(|i| c[i][0] * c[(i + 1) % 4][1] - c[(i + 1) % 4][0] * c[i][1]).sum();
    let convex = (0..4).all(|i| {
        let (a, b, d) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        let cross = (b[0] - a[0]) * (d[1] - b[1]) - (b[1] - a[1]) * (d[0] - b[0]);
        cross * area2 > 0.0
    });
    let order = "四個角要依序點：近左 → 近右 → 遠右 → 遠左（從這支機位看）";
    if area2.abs() / 2.0 < 400.0 {
        return Some(format!("四個角圍出來的範圍太小。{order}"));
    }
    if !convex {
        return Some(format!("四個角連起來交叉了，順序不對。{order}"));
    }
    if area2 > 0.0 {
        return Some(format!("左右點反了（或畫面是鏡像，例如前鏡頭）。{order}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_and_names() {
        assert_eq!(CourtPoint::FarLeft.position(), [-3.05, 6.70, 0.0]);
        assert_eq!(CourtPoint::from_name("near_short_service_right"), Some(CourtPoint::NearShortServiceRight));
        assert!(!CourtPoint::NetLeftPostTop.on_floor());
    }

    #[test]
    fn gb_conversion() {
        assert_eq!(from_good_badminton([0.0, 0.0]), [-3.05, 6.70]);
        let p = from_good_badminton([6.1, 13.4]);
        assert!((p[0] - 3.05).abs() < 1e-9 && (p[1] + 6.70).abs() < 1e-9);
    }

    #[test]
    fn zones() {
        let z = zone_of([1.2, -1.5], Side::Near, Handedness::Right);
        assert_eq!(z.label_zh(), "正手網前");
        let z = zone_of([1.2, 5.5], Side::Far, Handedness::Right);
        assert_eq!(z.label_zh(), "反手後場");
    }
}

#[cfg(test)]
mod corner_order_tests {
    use super::corner_order_problem;

    const OK: [[f64; 2]; 4] = [[272.52, 863.76], [1201.45, 1031.10], [1254.44, 401.34], [880.18, 377.64]];

    #[test]
    fn correct_order_passes() {
        assert_eq!(corner_order_problem(&OK), None);
    }

    /// 以前左右對調也被接受，之後所有左右判斷都鏡射。
    #[test]
    fn swapped_left_right_is_rejected() {
        let c = [OK[1], OK[0], OK[3], OK[2]];
        assert!(corner_order_problem(&c).unwrap().contains("左右"));
    }

    #[test]
    fn bowtie_is_rejected() {
        let c = [OK[0], OK[1], OK[3], OK[2]];
        assert!(corner_order_problem(&c).unwrap().contains("交叉"));
    }
}
