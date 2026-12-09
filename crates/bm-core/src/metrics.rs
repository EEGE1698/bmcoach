//! 各外掛回報的關鍵數字（`PluginResult.metrics`）：中文名稱、顯示方式、建範本時的容許範圍。
//! 範本比對、長期追蹤、介面都用這一份，名稱才會一致。

/// 中文名稱、顯示倍率、單位、小數位。
pub fn metric_label(key: &str) -> Option<(&'static str, f64, &'static str, usize)> {
    Some(match key {
        "footwork.split_rate" => ("墊步出現率", 100.0, "%", 0),
        "footwork.split_land_s" => ("墊步落地時機（相對對手擊球）", 1.0, " 秒", 2),
        "footwork.first_step_s" => ("第一步啟動", 1.0, " 秒", 2),
        "kinetic.sequence_ok_rate" => ("上手發力順序正確率", 100.0, "%", 0),
        "landing.valgus_events" => ("跨步膝內扣次數", 1.0, " 次", 0),
        "racket.contact_forward_m" => ("上手擊球點在肩膀前方", 100.0, " cm", 0),
        "strokes.attack_ratio" => ("進攻比例（殺、切、網前、推）", 100.0, "%", 0),
        "tactics.rear_left_backhand_rate" => ("後場左側用反手", 100.0, "%", 0),
        "strokes.share.smash" => ("殺球比例", 100.0, "%", 0),
        "strokes.share.clear" => ("高遠球比例", 100.0, "%", 0),
        "strokes.share.drop" => ("切球比例", 100.0, "%", 0),
        "strokes.share.net" => ("網前小球比例", 100.0, "%", 0),
        "racket.head_speed_mps" => ("拍頭速度", 1.0, " m/s", 0),
        _ => return None,
    })
}

/// 發現對應到哪一項可以跨分析追蹤的數字（「這週練習」旁邊要畫它的變化）。
/// 沒有單一數字能代表的發現（例如落地太硬、後場球路太好猜）回 None。
pub fn metric_for_finding(finding_id: &str) -> Option<&'static str> {
    Some(match finding_id {
        "footwork:split_step_rate" | "contrast:split" => "footwork.split_rate",
        "footwork:split_step_timing" => "footwork.split_land_s",
        "footwork:first_step_late" | "contrast:first" => "footwork.first_step_s",
        "landing:valgus" => "landing.valgus_events",
        "chain:arm_first" | "chain:good" => "kinetic.sequence_ok_rate",
        "racket:contact_behind" => "racket.contact_forward_m",
        "tactics:rear_backhand" => "tactics.rear_left_backhand_rate",
        _ => return None,
    })
}

/// 依指標的顯示方式格式化（例：0.35 → 「35%」）。
pub fn fmt_metric(key: &str, v: f64) -> String {
    match metric_label(key) {
        Some((_, k, u, d)) => format!("{:.*}{u}", d, v * k),
        None => format!("{v:.2}"),
    }
}

/// 從影片建範本時，單一樣本的容許範圍（±）：比例 ±10 個百分點、秒 ±0.04、公尺 ±0.05、次數 ±1，其他 ±15%。
pub fn tolerance(key: &str, mean: f64) -> f64 {
    if key.ends_with("_rate") || key.contains(".share.") || key.ends_with("_ratio") {
        0.10
    } else if key.ends_with("_s") {
        0.04
    } else if key.ends_with("_m") {
        0.05
    } else if key.ends_with("_events") {
        1.0
    } else {
        (0.15 * mean.abs()).max(0.01)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_and_tolerance() {
        assert_eq!(fmt_metric("footwork.split_rate", 0.5), "50%");
        assert_eq!(fmt_metric("footwork.first_step_s", 0.234), "0.23 秒");
        assert_eq!(tolerance("strokes.share.smash", 0.3), 0.10);
        assert_eq!(tolerance("footwork.first_step_s", 0.3), 0.04);
        assert!((tolerance("racket.head_speed_mps", 30.0) - 4.5).abs() < 1e-9);
    }

    /// 每個對應到的數字都要是有名稱、能畫成曲線的指標
    #[test]
    fn findings_map_to_known_metrics() {
        for id in ["footwork:split_step_rate", "footwork:split_step_timing", "footwork:first_step_late", "landing:valgus", "chain:arm_first", "racket:contact_behind", "tactics:rear_backhand", "contrast:split", "contrast:first"] {
            let k = metric_for_finding(id).unwrap_or_else(|| panic!("{id} 沒有對應的數字"));
            assert!(metric_label(k).is_some(), "{id} → {k} 不是有名稱的指標");
        }
        assert_eq!(metric_for_finding("landing:stiff"), None);
    }
}
