//! 三值量測：有、沒有、看不到。
//!
//! 規格 §0.3 第 10 條：「看不到」不是「沒有」。這個型別刻意**不提供** `Default`、
//! `unwrap_or` 之類能把「看不到」默默換成某個值的方法；要取值只能透過 [`Obs::seen`]
//! 明確處理兩種情況。布林事件用 `Obs<bool>`：`Seen(true)`＝有、`Seen(false)`＝沒有、
//! `Unseen(..)`＝看不到。

use serde::{Deserialize, Serialize};

/// 看不到的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unseen {
    /// 被擋住（球網、搭檔、對手）
    Occluded,
    /// 出框
    OutOfFrame,
    /// 模型信心不足
    LowConfidence,
    /// 畫面模糊
    Blurred,
    /// 這個角度量這個指標不準（§13.12 可觀測度）
    LowObservability,
    /// 品質檢查沒過（骨長、速度上限、跨機位不一致）
    Inconsistent,
    /// 這段沒有資料（模型沒跑、訊號缺）
    NoData,
}

impl Unseen {
    pub fn label_zh(self) -> &'static str {
        match self {
            Unseen::Occluded => "被擋住",
            Unseen::OutOfFrame => "出框",
            Unseen::LowConfidence => "辨識信心不足",
            Unseen::Blurred => "畫面模糊",
            Unseen::LowObservability => "這個角度量不準",
            Unseen::Inconsistent => "品質檢查未通過",
            Unseen::NoData => "沒有資料",
        }
    }
}

/// 一個量測：看到了（帶值），或看不到（帶原因）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Obs<T> {
    Seen(T),
    Unseen(Unseen),
}

impl<T> Obs<T> {
    pub fn seen(&self) -> Option<&T> {
        match self {
            Obs::Seen(v) => Some(v),
            Obs::Unseen(_) => None,
        }
    }

    pub fn into_seen(self) -> Option<T> {
        match self {
            Obs::Seen(v) => Some(v),
            Obs::Unseen(_) => None,
        }
    }

    pub fn is_seen(&self) -> bool {
        matches!(self, Obs::Seen(_))
    }

    pub fn unseen_reason(&self) -> Option<Unseen> {
        match self {
            Obs::Unseen(r) => Some(*r),
            Obs::Seen(_) => None,
        }
    }

    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> Obs<U> {
        match self {
            Obs::Seen(v) => Obs::Seen(f(v)),
            Obs::Unseen(r) => Obs::Unseen(r),
        }
    }

    pub fn and_then<U>(self, f: impl FnOnce(T) -> Obs<U>) -> Obs<U> {
        match self {
            Obs::Seen(v) => f(v),
            Obs::Unseen(r) => Obs::Unseen(r),
        }
    }

    /// 兩個都看到才算看到；看不到時保留第一個看不到的原因。
    pub fn zip<U>(self, other: Obs<U>) -> Obs<(T, U)> {
        match (self, other) {
            (Obs::Seen(a), Obs::Seen(b)) => Obs::Seen((a, b)),
            (Obs::Unseen(r), _) => Obs::Unseen(r),
            (_, Obs::Unseen(r)) => Obs::Unseen(r),
        }
    }

    pub fn as_ref(&self) -> Obs<&T> {
        match self {
            Obs::Seen(v) => Obs::Seen(v),
            Obs::Unseen(r) => Obs::Unseen(*r),
        }
    }
}

impl<T: Copy> Obs<T> {
    pub fn get(&self) -> Option<T> {
        self.seen().copied()
    }
}

/// 一串量測裡最常見的「看不到」原因；全部看得到時回傳 `None`。
pub fn dominant_reason<'a, T: 'a>(items: impl IntoIterator<Item = &'a Obs<T>>) -> Option<Unseen> {
    let mut counts: std::collections::BTreeMap<Unseen, u32> = std::collections::BTreeMap::new();
    for o in items {
        if let Some(r) = o.unseen_reason() {
            *counts.entry(r).or_insert(0) += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, c)| *c).map(|(r, _)| r)
}

/// 布林事件的覆蓋率：有幾次、沒有幾次、看不到幾次。
///
/// 比率只用看得到的當分母（§10.8）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coverage {
    pub yes: u32,
    pub no: u32,
    pub unseen: u32,
}

impl Coverage {
    pub fn add(&mut self, o: &Obs<bool>) {
        match o {
            Obs::Seen(true) => self.yes += 1,
            Obs::Seen(false) => self.no += 1,
            Obs::Unseen(_) => self.unseen += 1,
        }
    }

    pub fn from_obs<'a>(items: impl IntoIterator<Item = &'a Obs<bool>>) -> Self {
        let mut c = Coverage::default();
        for o in items {
            c.add(o);
        }
        c
    }

    pub fn seen(&self) -> u32 {
        self.yes + self.no
    }

    pub fn total(&self) -> u32 {
        self.yes + self.no + self.unseen
    }

    /// 看得到的裡面「有」的比例；一次都看不到時回傳 `None`。
    pub fn rate_yes(&self) -> Option<f64> {
        if self.seen() == 0 {
            None
        } else {
            Some(self.yes as f64 / self.seen() as f64)
        }
    }

    pub fn unseen_frac(&self) -> f64 {
        if self.total() == 0 {
            0.0
        } else {
            self.unseen as f64 / self.total() as f64
        }
    }

    /// 例：「墊步 5/12，另 4 球看不到」
    pub fn describe_zh(&self, label: &str) -> String {
        let mut s = format!("{label} {}/{}", self.yes, self.seen());
        if self.unseen > 0 {
            s.push_str(&format!("，另 {} 球看不到", self.unseen));
        }
        s
    }
}

/// 連續量測的統計：只用看得到的。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SeenStats {
    pub n_seen: u32,
    pub n_unseen: u32,
    pub mean: f64,
    pub sd: f64,
    pub min: f64,
    pub max: f64,
}

impl SeenStats {
    pub fn of<'a>(items: impl IntoIterator<Item = &'a Obs<f64>>) -> Self {
        let mut vals = Vec::new();
        let mut n_unseen = 0;
        for o in items {
            match o {
                Obs::Seen(v) if v.is_finite() => vals.push(*v),
                Obs::Seen(_) => n_unseen += 1,
                Obs::Unseen(_) => n_unseen += 1,
            }
        }
        let n = vals.len();
        if n == 0 {
            return SeenStats { n_seen: 0, n_unseen, mean: f64::NAN, sd: f64::NAN, min: f64::NAN, max: f64::NAN };
        }
        let mean = vals.iter().sum::<f64>() / n as f64;
        let var = if n > 1 { vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0) } else { 0.0 };
        let min = vals.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = vals.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        SeenStats { n_seen: n as u32, n_unseen, mean, sd: var.sqrt(), min, max }
    }

    pub fn has_data(&self) -> bool {
        self.n_seen > 0
    }

    /// 平均值的標準誤。
    pub fn se(&self) -> f64 {
        if self.n_seen == 0 {
            f64::NAN
        } else {
            self.sd / (self.n_seen as f64).sqrt()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_uses_seen_as_denominator() {
        let obs = [
            Obs::Seen(true),
            Obs::Seen(false),
            Obs::Unseen(Unseen::Occluded),
            Obs::Seen(true),
            Obs::Unseen(Unseen::LowConfidence),
        ];
        let c = Coverage::from_obs(obs.iter());
        assert_eq!(c, Coverage { yes: 2, no: 1, unseen: 2 });
        assert_eq!(c.rate_yes(), Some(2.0 / 3.0));
        assert_eq!(c.describe_zh("墊步"), "墊步 2/3，另 2 球看不到");
    }

    #[test]
    fn nothing_seen_has_no_rate() {
        let c = Coverage { yes: 0, no: 0, unseen: 4 };
        assert_eq!(c.rate_yes(), None);
        assert_eq!(c.unseen_frac(), 1.0);
    }

    #[test]
    fn zip_keeps_first_unseen_reason() {
        let a: Obs<f64> = Obs::Unseen(Unseen::Occluded);
        let b: Obs<f64> = Obs::Unseen(Unseen::Blurred);
        assert_eq!(a.zip(b), Obs::Unseen(Unseen::Occluded));
        assert_eq!(Obs::Seen(1.0).zip(Obs::Seen(2.0)), Obs::Seen((1.0, 2.0)));
    }

    #[test]
    fn stats_ignore_unseen() {
        let v = [Obs::Seen(1.0), Obs::Unseen(Unseen::NoData), Obs::Seen(3.0)];
        let s = SeenStats::of(v.iter());
        assert_eq!(s.n_seen, 2);
        assert_eq!(s.n_unseen, 1);
        assert!((s.mean - 2.0).abs() < 1e-12);
    }

    #[test]
    fn serde_roundtrip() {
        let o: Obs<Option<f64>> = Obs::Seen(None);
        let s = serde_json::to_string(&o).unwrap();
        let back: Obs<Option<f64>> = serde_json::from_str(&s).unwrap();
        assert_eq!(o, back);
        let u: Obs<f64> = Obs::Unseen(Unseen::LowObservability);
        assert_eq!(serde_json::to_string(&u).unwrap(), r#"{"unseen":"low_observability"}"#);
    }

    #[test]
    fn dominant_reason_picks_most_common() {
        let v: Vec<Obs<f64>> = vec![
            Obs::Unseen(Unseen::Occluded),
            Obs::Unseen(Unseen::LowConfidence),
            Obs::Unseen(Unseen::Occluded),
            Obs::Seen(1.0),
        ];
        assert_eq!(dominant_reason(v.iter()), Some(Unseen::Occluded));
    }
}
