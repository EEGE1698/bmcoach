//! 羽球飛行物理（§11.7 假設推算）。
//!
//! 羽球的空氣阻力與速度平方成正比，軌跡跟拋物線差很多：
//! `dv/dt = g − (g / U∞²)·|v|·v`，U∞ 是終端速度（自由落下最後的穩定速度）。
//! U∞ 逐條軌跡擬合；6.7 m/s 只是初始猜測值。
//! 假設推算只做時間平移：「早到 Δt，球會在哪裡」，不另外生成身體動作。

use bm_core::math::{norm3, V3};

pub const G: f64 = 9.81;
/// 初始猜測值，逐條擬合。
pub const DEFAULT_TERMINAL_V: f64 = 6.7;
const DT: f64 = 0.001;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub p: V3,
    pub v: V3,
}

pub fn accel(v: V3, u_inf: f64) -> V3 {
    let s = norm3(v);
    let k = G / (u_inf * u_inf);
    [-k * s * v[0], -k * s * v[1], -G - k * s * v[2]]
}

pub fn step_rk4(st: State, dt: f64, u_inf: f64) -> State {
    let add = |a: V3, b: V3, h: f64| [a[0] + h * b[0], a[1] + h * b[1], a[2] + h * b[2]];
    let k1v = accel(st.v, u_inf);
    let k1p = st.v;
    let v2 = add(st.v, k1v, dt / 2.0);
    let k2v = accel(v2, u_inf);
    let k2p = v2;
    let v3 = add(st.v, k2v, dt / 2.0);
    let k3v = accel(v3, u_inf);
    let k3p = v3;
    let v4 = add(st.v, k3v, dt);
    let k4v = accel(v4, u_inf);
    let k4p = v4;
    let comb = |a: V3, b: V3, c: V3, d: V3| {
        [(a[0] + 2.0 * b[0] + 2.0 * c[0] + d[0]) / 6.0, (a[1] + 2.0 * b[1] + 2.0 * c[1] + d[1]) / 6.0, (a[2] + 2.0 * b[2] + 2.0 * c[2] + d[2]) / 6.0]
    };
    State { p: add(st.p, comb(k1p, k2p, k3p, k4p), dt), v: add(st.v, comb(k1v, k2v, k3v, k4v), dt) }
}

/// 從 `t0` 的狀態模擬，回傳各時間點的位置（`times` 需遞增且不早於 `t0`）。
pub fn simulate_at(st0: State, t0: f64, times: &[f64], u_inf: f64) -> Vec<V3> {
    let mut out = Vec::with_capacity(times.len());
    let mut st = st0;
    let mut t = t0;
    for &target in times {
        while t + DT <= target {
            st = step_rk4(st, DT, u_inf);
            t += DT;
        }
        let rem = target - t;
        let s = if rem > 1e-12 { step_rk4(st, rem, u_inf) } else { st };
        out.push(s.p);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitResult {
    pub t0: f64,
    pub p0: V3,
    pub v0: V3,
    pub u_inf: f64,
    pub rmse_m: f64,
}

impl FitResult {
    /// 擬合軌跡在時間 t 的位置。t 早於看到的第一個點就不推（往回外推沒有資料撐，
    /// 以前會悄悄換成第一個點的位置，結果「早 0.15 秒」其實只早了一點點）。
    pub fn position_at(&self, t: f64) -> Option<V3> {
        if t < self.t0 - 1e-9 {
            return None;
        }
        Some(simulate_at(State { p: self.p0, v: self.v0 }, self.t0, &[t], self.u_inf)[0])
    }
}

/// 終端速度的弱先驗權重：位置雜訊 0.05 m ÷ ln U∞ 容許 0.3。
/// 慢球點少時終端速度幾乎不受資料約束，沒有先驗會飛到天文數字（落點外推跟著錯）。
const TERMINAL_V_PRIOR_W: f64 = 0.167;

fn position_residuals(th: &[f64; 7], t0: f64, times: &[f64], pts: &[V3]) -> Vec<f64> {
    let u = th[6].exp();
    let sim = simulate_at(State { p: [th[0], th[1], th[2]], v: [th[3], th[4], th[5]] }, t0, times, u);
    sim.iter().zip(pts).flat_map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]]).collect()
}

fn residuals(th: &[f64; 7], t0: f64, times: &[f64], pts: &[V3]) -> Vec<f64> {
    let mut r = position_residuals(th, t0, times, pts);
    r.push(TERMINAL_V_PRIOR_W * (th[6] - DEFAULT_TERMINAL_V.ln()));
    r
}

/// Levenberg–Marquardt 擬合起點、初速、終端速度。至少 6 個 3D 點。
pub fn fit(times: &[f64], pts: &[V3]) -> Option<FitResult> {
    if times.len() < 6 || times.len() != pts.len() {
        return None;
    }
    let t0 = times[0];
    let dt = times[2] - times[0];
    if dt <= 0.0 {
        return None;
    }
    let v_guess = [(pts[2][0] - pts[0][0]) / dt, (pts[2][1] - pts[0][1]) / dt, (pts[2][2] - pts[0][2]) / dt];
    let mut th = [pts[0][0], pts[0][1], pts[0][2], v_guess[0], v_guess[1], v_guess[2], DEFAULT_TERMINAL_V.ln()];
    let cost = |th: &[f64; 7]| residuals(th, t0, times, pts).iter().map(|r| r * r).sum::<f64>();
    let mut c = cost(&th);
    let mut lambda = 1e-3;
    for _ in 0..100 {
        let r = residuals(&th, t0, times, pts);
        let m = r.len();
        let mut jac = vec![[0.0f64; 7]; m];
        for k in 0..7 {
            let h = 1e-6 * th[k].abs().max(1.0);
            let mut tp = th;
            tp[k] += h;
            let mut tm = th;
            tm[k] -= h;
            let rp = residuals(&tp, t0, times, pts);
            let rm = residuals(&tm, t0, times, pts);
            for i in 0..m {
                jac[i][k] = (rp[i] - rm[i]) / (2.0 * h);
            }
        }
        let mut a = [[0.0f64; 7]; 7];
        let mut g = [0.0f64; 7];
        for i in 0..m {
            for p in 0..7 {
                g[p] += jac[i][p] * r[i];
                for q in 0..7 {
                    a[p][q] += jac[i][p] * jac[i][q];
                }
            }
        }
        let mut improved = false;
        for _ in 0..10 {
            let mut aa = a;
            for (p, row) in aa.iter_mut().enumerate() {
                row[p] += lambda * a[p][p].max(1e-12);
            }
            let neg_g = g.map(|x| -x);
            let Some(delta) = solve7(aa, neg_g) else { break };
            let mut tn = th;
            for k in 0..7 {
                tn[k] += delta[k];
            }
            let cn = cost(&tn);
            if cn < c {
                let rel = (c - cn) / c.max(1e-30);
                th = tn;
                c = cn;
                lambda *= 0.3;
                improved = true;
                if rel < 1e-12 {
                    return Some(make(th, t0, times, pts));
                }
                break;
            }
            lambda *= 10.0;
        }
        if !improved {
            break;
        }
    }
    Some(make(th, t0, times, pts))
}

/// 回報的 rmse 只算位置誤差（不含先驗那一項）。
fn make(th: [f64; 7], t0: f64, times: &[f64], pts: &[V3]) -> FitResult {
    let pos_cost: f64 = position_residuals(&th, t0, times, pts).iter().map(|r| r * r).sum();
    FitResult { t0, p0: [th[0], th[1], th[2]], v0: [th[3], th[4], th[5]], u_inf: th[6].exp(), rmse_m: (pos_cost / times.len() as f64).sqrt() }
}

fn solve7(mut a: [[f64; 7]; 7], mut b: [f64; 7]) -> Option<[f64; 7]> {
    for col in 0..7 {
        let piv = (col..7).max_by(|&i, &j| a[i][col].abs().partial_cmp(&a[j][col].abs()).unwrap_or(std::cmp::Ordering::Equal))?;
        if a[piv][col].abs() < 1e-18 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for r in col + 1..7 {
            let f = a[r][col] / a[col][col];
            for c in col..7 {
                a[r][c] -= f * a[col][c];
            }
            b[r] -= f * b[col];
        }
    }
    let mut x = [0.0; 7];
    for r in (0..7).rev() {
        let s: f64 = (r + 1..7).map(|c| a[r][c] * x[c]).sum();
        x[r] = (b[r] - s) / a[r][r];
    }
    Some(x)
}

/// 假設推算：如果早 `dt_earlier` 秒擊球，球的位置與高度差。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WhatIf {
    pub t_contact: f64,
    pub dt_earlier: f64,
    pub pos_actual: V3,
    pub pos_earlier: V3,
    pub height_gain_m: f64,
}

/// 擊球前看到的軌跡不夠長（短於 `dt_earlier`）就回 None：那一段推不出來，不拿別的時間頂替。
pub fn what_if_earlier(f: &FitResult, t_contact: f64, dt_earlier: f64) -> Option<WhatIf> {
    let a = f.position_at(t_contact)?;
    let e = f.position_at(t_contact - dt_earlier)?;
    Some(WhatIf { t_contact, dt_earlier, pos_actual: a, pos_earlier: e, height_gain_m: e[2] - a[2] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_at_terminal_velocity() {
        let mut st = State { p: [0.0, 0.0, 10.0], v: [0.0, 0.0, 0.0] };
        for _ in 0..5000 {
            st = step_rk4(st, 0.001, 6.7);
        }
        assert!((st.v[2] + 6.7).abs() < 0.01, "v={}", st.v[2]);
    }

    #[test]
    fn fit_recovers_terminal_velocity() {
        let truth = State { p: [0.2, -5.0, 2.6], v: [1.0, 22.0, 9.0] };
        let times: Vec<f64> = (0..36).map(|i| i as f64 / 30.0).collect();
        let pts = simulate_at(truth, 0.0, &times, 6.9);
        let f = fit(&times, &pts).unwrap();
        assert!((f.u_inf - 6.9).abs() < 0.07, "U∞={}", f.u_inf);
        assert!(f.rmse_m < 0.01, "rmse={}", f.rmse_m);
        let w = what_if_earlier(&f, 1.0, 0.15).unwrap();
        assert!(w.height_gain_m > 0.0, "球在下墜段，早到應該擊球點更高：{}", w.height_gain_m);
        // 擊球前只看到 1.0 秒的軌跡：要往前推 1.2 秒就推不出來，不能拿第一個點頂替
        assert!(what_if_earlier(&f, 1.0, 1.2).is_none());
        assert_eq!(f.position_at(f.t0 - 0.05), None);
    }

    /// 固定種子的常態亂數（測試用，不依賴外部套件）。
    struct Rng(u64);
    impl Rng {
        fn uniform(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }
        fn normal(&mut self) -> f64 {
            (-2.0 * self.uniform().ln()).sqrt() * (2.0 * std::f64::consts::PI * self.uniform()).cos()
        }
    }

    /// 慢球（放網）只有 8 點、位置雜訊 2 cm：以前終端速度會飛到 1e205 甚至 inf，落點外推跟著錯。
    #[test]
    fn slow_noisy_shot_keeps_terminal_velocity_sane() {
        let truth = State { p: [0.5, -0.8, 1.0], v: [0.3, 3.5, 2.0] };
        let times: Vec<f64> = (0..8).map(|i| i as f64 * 0.02).collect();
        let clean = simulate_at(truth, 0.0, &times, DEFAULT_TERMINAL_V);
        let mut rng = Rng(42);
        let mut wild = 0;
        let mut rmse_ok = 0;
        for _ in 0..200 {
            let pts: Vec<V3> = clean.iter().map(|p| [p[0] + 0.02 * rng.normal(), p[1] + 0.02 * rng.normal(), p[2] + 0.02 * rng.normal()]).collect();
            let f = fit(&times, &pts).unwrap();
            if !(2.0..=30.0).contains(&f.u_inf) {
                wild += 1;
            }
            // 回報的 rmse 是位置誤差（不含先驗那一項）：2 cm 雜訊時約 3 cm 上下
            if f.rmse_m.is_finite() && f.rmse_m < 0.06 {
                rmse_ok += 1;
            }
        }
        assert_eq!(wild, 0, "終端速度離譜的次數");
        assert!(rmse_ok >= 190, "rmse 不合理的次數太多：{}", 200 - rmse_ok);
    }

    #[test]
    fn far_from_parabola() {
        // 同樣初速，無阻力會飛得遠很多（「空氣牆」）
        let st = State { p: [0.0, 0.0, 1.0], v: [0.0, 30.0, 10.0] };
        let with_drag = simulate_at(st, 0.0, &[1.2], 6.7)[0];
        let no_drag_y = 30.0 * 1.2;
        assert!(with_drag[1] < 0.4 * no_drag_y, "y={}", with_drag[1]);
    }
}
