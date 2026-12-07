//! 共同時間軸：一律用整數微秒。

use serde::{Deserialize, Serialize};

/// 共同時間軸上的時間（微秒）。
pub type TimeUs = i64;

pub fn s_to_us(s: f64) -> TimeUs {
    (s * 1_000_000.0).round() as TimeUs
}

pub fn us_to_s(t: TimeUs) -> f64 {
    t as f64 / 1_000_000.0
}

/// 「分:秒.十分之一秒」，例：`02:13.5`。
pub fn clock(t: TimeUs) -> String {
    let neg = t < 0;
    let a = t.unsigned_abs();
    let tenths = (a + 50_000) / 100_000;
    let m = tenths / 600;
    let s = (tenths % 600) / 10;
    let d = tenths % 10;
    format!("{}{:02}:{:02}.{}", if neg { "-" } else { "" }, m, s, d)
}

/// 某支機位的檔案時間 → 共同時間軸：`t_ref = scale * t + shift_us`。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimeMap {
    pub scale: f64,
    pub shift_us: f64,
}

impl TimeMap {
    pub const IDENTITY: TimeMap = TimeMap { scale: 1.0, shift_us: 0.0 };

    /// 由聲音對時結果建立 B 機位的映射。
    ///
    /// `offset_us`：同一事件在 B 檔案的時間減 A 檔案的時間；
    /// `drift_ppm`：B 時鐘相對 A 的快慢（百萬分之一）。
    /// 關係式 `t_B = t_A * (1 + d) + L`，所以 `t_A = (t_B - L) / (1 + d)`。
    pub fn from_sync(offset_us: f64, drift_ppm: f64) -> Self {
        let k = 1.0 + drift_ppm * 1e-6;
        TimeMap { scale: 1.0 / k, shift_us: -offset_us / k }
    }

    pub fn apply(&self, t: TimeUs) -> TimeUs {
        (t as f64 * self.scale + self.shift_us).round() as TimeUs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_format() {
        assert_eq!(clock(133_500_000), "02:13.5");
        assert_eq!(clock(0), "00:00.0");
        assert_eq!(clock(59_960_000), "01:00.0");
    }

    #[test]
    fn timemap_inverts_sync() {
        let m = TimeMap::from_sync(250_000.0, 0.0);
        // 事件在 A 的 1.0 s，在 B 的 1.25 s
        assert_eq!(m.apply(1_250_000), 1_000_000);
    }
}

/// 現在的 Unix 時間（秒）。
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}
