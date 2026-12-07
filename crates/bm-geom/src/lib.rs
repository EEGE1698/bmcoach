//! 幾何：球場標定（單應矩陣）、由球場平面估計相機、多機位三角化、可觀測度（§13.2、§13.4、§13.12）。

use bm_core::math::{apply_h, cross3, dot3, mat3_inv, mat3_vec, normalize3, sub3, M3, V2, V3};
use bm_core::obs::{Obs, Unseen};
use nalgebra::{DMatrix, Matrix3, Vector3};
use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum GeomError {
    TooFewPoints { need: usize, got: usize },
    Degenerate(&'static str),
    NoFocal,
}

impl fmt::Display for GeomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GeomError::TooFewPoints { need, got } => write!(f, "對應點不足：需要 {need} 個，只有 {got} 個"),
            GeomError::Degenerate(why) => write!(f, "點的分布退化，無法求解：{why}"),
            GeomError::NoFocal => write!(f, "單一球場平面估不出焦距（多半是幾乎正對球場拍），請提供鏡頭內參"),
        }
    }
}

impl std::error::Error for GeomError {}

/// 單應矩陣：把來源平面上的點映到目標平面（本系統慣例：球場 → 畫面）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography {
    pub m: M3,
}

impl Homography {
    /// 正規化 DLT（Hartley）。至少 4 組對應點。
    pub fn fit(src: &[V2], dst: &[V2]) -> Result<Homography, GeomError> {
        // NaN／無限大進到 SVD 會無窮迴圈，先擋
        if src.iter().chain(dst).flatten().any(|v| !v.is_finite()) {
            return Err(GeomError::Degenerate("座標含無效數值（NaN 或無限大）"));
        }
        let n = src.len().min(dst.len());
        if n < 4 {
            return Err(GeomError::TooFewPoints { need: 4, got: n });
        }
        let (src_n, t_src) = normalize(&src[..n])?;
        let (dst_n, t_dst) = normalize(&dst[..n])?;
        let rows = (2 * n).max(9); // 只有 4 點時補零列，SVD 才拿得到零空間
        let mut a = DMatrix::<f64>::zeros(rows, 9);
        for i in 0..n {
            let (x, y) = (src_n[i][0], src_n[i][1]);
            let (u, v) = (dst_n[i][0], dst_n[i][1]);
            let r0 = [-x, -y, -1.0, 0.0, 0.0, 0.0, u * x, u * y, u];
            let r1 = [0.0, 0.0, 0.0, -x, -y, -1.0, v * x, v * y, v];
            for j in 0..9 {
                a[(2 * i, j)] = r0[j];
                a[(2 * i + 1, j)] = r1[j];
            }
        }
        let svd = a.svd(false, true);
        let v_t = svd.v_t.ok_or(GeomError::Degenerate("SVD 失敗"))?;
        let (imin, _) = svd
            .singular_values
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .ok_or(GeomError::Degenerate("沒有奇異值"))?;
        let h = v_t.row(imin);
        let hn = Matrix3::new(h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7], h[8]);
        let t_dst_inv = t_dst.try_inverse().ok_or(GeomError::Degenerate("正規化矩陣不可逆"))?;
        let mut hm = t_dst_inv * hn * t_src;
        let s = if hm[(2, 2)].abs() > 1e-12 { hm[(2, 2)] } else { hm.norm() };
        hm /= s;
        Ok(Homography { m: to_m3(&hm) })
    }

    pub fn apply(&self, p: V2) -> Option<V2> {
        apply_h(&self.m, p)
    }

    pub fn inverse(&self) -> Option<Homography> {
        mat3_inv(&self.m).map(|m| Homography { m })
    }

    /// 重投影誤差（目標平面單位，例如像素）。
    pub fn rmse(&self, src: &[V2], dst: &[V2]) -> f64 {
        let mut s = 0.0;
        let mut n = 0;
        for (a, b) in src.iter().zip(dst) {
            if let Some(p) = self.apply(*a) {
                s += (p[0] - b[0]).powi(2) + (p[1] - b[1]).powi(2);
                n += 1;
            }
        }
        if n == 0 {
            f64::INFINITY
        } else {
            (s / n as f64).sqrt()
        }
    }
}

fn normalize(pts: &[V2]) -> Result<(Vec<V2>, Matrix3<f64>), GeomError> {
    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let cy = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let d = pts.iter().map(|p| ((p[0] - cx).powi(2) + (p[1] - cy).powi(2)).sqrt()).sum::<f64>() / n;
    if d < 1e-12 {
        return Err(GeomError::Degenerate("所有點重疊"));
    }
    let s = std::f64::consts::SQRT_2 / d;
    let t = Matrix3::new(s, 0.0, -s * cx, 0.0, s, -s * cy, 0.0, 0.0, 1.0);
    Ok((pts.iter().map(|p| [s * (p[0] - cx), s * (p[1] - cy)]).collect(), t))
}

fn to_m3(m: &Matrix3<f64>) -> M3 {
    [[m[(0, 0)], m[(0, 1)], m[(0, 2)]], [m[(1, 0)], m[(1, 1)], m[(1, 2)]], [m[(2, 0)], m[(2, 1)], m[(2, 2)]]]
}

fn from_m3(m: &M3) -> Matrix3<f64> {
    Matrix3::new(m[0][0], m[0][1], m[0][2], m[1][0], m[1][1], m[1][2], m[2][0], m[2][1], m[2][2])
}

/// 針孔相機：`X_cam = R · X_world + t`，OpenCV 慣例（x 右、y 下、z 前）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub f: f64,
    pub cx: f64,
    pub cy: f64,
    pub r: M3,
    pub t: V3,
}

impl Camera {
    /// 從 `eye` 看向 `target`，世界座標 z 向上。
    pub fn look_at(eye: V3, target: V3, f: f64, width: u32, height: u32) -> Option<Camera> {
        let z = normalize3(sub3(target, eye))?;
        let x = normalize3(cross3(z, [0.0, 0.0, 1.0]))?;
        let y = cross3(z, x);
        let r = [x, y, z];
        let t = mat3_vec(&r, eye);
        Some(Camera { f, cx: width as f64 / 2.0, cy: height as f64 / 2.0, r, t: [-t[0], -t[1], -t[2]] })
    }

    /// 相機中心在世界座標的位置：`-Rᵀ t`。
    pub fn center(&self) -> V3 {
        let rt = bm_core::math::mat3_transpose(&self.r);
        let c = mat3_vec(&rt, self.t);
        [-c[0], -c[1], -c[2]]
    }

    pub fn to_cam(&self, x: V3) -> V3 {
        let v = mat3_vec(&self.r, x);
        [v[0] + self.t[0], v[1] + self.t[1], v[2] + self.t[2]]
    }

    /// 投影到畫面；點在相機後方時是「看不到」。
    pub fn project(&self, x: V3) -> Obs<V2> {
        let c = self.to_cam(x);
        if c[2] <= 1e-6 {
            return Obs::Unseen(Unseen::OutOfFrame);
        }
        Obs::Seen([self.f * c[0] / c[2] + self.cx, self.f * c[1] / c[2] + self.cy])
    }

    /// 3×4 投影矩陣 `K [R | t]`。
    pub fn projection(&self) -> [[f64; 4]; 3] {
        let k = [[self.f, 0.0, self.cx], [0.0, self.f, self.cy], [0.0, 0.0, 1.0]];
        let mut p = [[0.0; 4]; 3];
        for (i, row) in p.iter_mut().enumerate() {
            for j in 0..3 {
                row[j] = (0..3).map(|m| k[i][m] * self.r[m][j]).sum();
            }
            row[3] = (0..3).map(|m| k[i][m] * self.t[m]).sum();
        }
        p
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CameraEstimate {
    pub camera: Camera,
    /// 兩條約束各自算出的焦距（像素）；差很多表示主點或方形像素的假設不成立。
    pub f_estimates: Vec<f64>,
}

/// 由「球場 → 畫面」的單應矩陣估計相機（假設主點在畫面中央、像素為正方形、無畸變）。
pub fn camera_from_court_homography(h: &Homography, width: u32, height: u32) -> Result<CameraEstimate, GeomError> {
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    let k0_inv = [[1.0, 0.0, -cx], [0.0, 1.0, -cy], [0.0, 0.0, 1.0]];
    let hp = bm_core::math::mat3_mul(&k0_inv, &h.m);
    let (h11, h12, h13) = (hp[0][0], hp[0][1], hp[0][2]);
    let (h21, h22, h23) = (hp[1][0], hp[1][1], hp[1][2]);
    let (h31, h32, h33) = (hp[2][0], hp[2][1], hp[2][2]);

    // 兩條正交約束（r1⊥r2、|r1|=|r2|）。相機軸跟球場某一軸平行時其中一條會退化，
    // 所以不直接平均兩個封閉解，而是在焦距上做一維搜尋，讓兩條約束的殘差加總最小。
    let resid = |f: f64| -> f64 {
        let g1 = [h11 / f, h21 / f, h31];
        let g2 = [h12 / f, h22 / f, h32];
        let (n1, n2) = (dot3(g1, g1).sqrt(), dot3(g2, g2).sqrt());
        if n1 < 1e-15 || n2 < 1e-15 {
            return f64::INFINITY;
        }
        let c = dot3(g1, g2) / (n1 * n2);
        (n1 / n2 - 1.0).powi(2) + c * c
    };
    let w = width.max(height) as f64;
    let (lo, hi) = ((0.15 * w).ln(), (12.0 * w).ln());
    let n_grid = 400;
    let mut best = (f64::INFINITY, 0usize);
    for i in 0..=n_grid {
        let f = (lo + (hi - lo) * i as f64 / n_grid as f64).exp();
        let r = resid(f);
        if r < best.0 {
            best = (r, i);
        }
    }
    if !best.0.is_finite() {
        return Err(GeomError::NoFocal);
    }
    // 黃金分割細修
    let step = (hi - lo) / n_grid as f64;
    let (mut a, mut b) = (lo + step * (best.1 as f64 - 1.0), lo + step * (best.1 as f64 + 1.0));
    let gr = (5f64.sqrt() - 1.0) / 2.0;
    for _ in 0..60 {
        let c = b - gr * (b - a);
        let d = a + gr * (b - a);
        if resid(c.exp()) < resid(d.exp()) {
            b = d;
        } else {
            a = c;
        }
    }
    let f = ((a + b) / 2.0).exp();
    let f_estimates = vec![f];
    if !(0.1 * width as f64..=20.0 * width as f64).contains(&f) || resid(f) > 0.05 {
        return Err(GeomError::NoFocal);
    }

    let g1 = [h11 / f, h21 / f, h31];
    let g2 = [h12 / f, h22 / f, h32];
    let g3 = [h13 / f, h23 / f, h33];
    let n1 = dot3(g1, g1).sqrt();
    let n2 = dot3(g2, g2).sqrt();
    if n1 < 1e-12 || n2 < 1e-12 {
        return Err(GeomError::Degenerate("單應矩陣欄向量為零"));
    }
    let mut lambda = 2.0 / (n1 + n2);
    for _ in 0..2 {
        let r1 = Vector3::new(g1[0], g1[1], g1[2]) * lambda;
        let r2 = Vector3::new(g2[0], g2[1], g2[2]) * lambda;
        let t = Vector3::new(g3[0], g3[1], g3[2]) * lambda;
        let r3 = r1.cross(&r2);
        let rm = Matrix3::from_columns(&[r1, r2, r3]);
        // 正交化：R = U Vᵀ
        let svd = rm.svd(true, true);
        let (u, v_t) = match (svd.u, svd.v_t) {
            (Some(u), Some(v)) => (u, v),
            _ => return Err(GeomError::Degenerate("旋轉矩陣 SVD 失敗")),
        };
        let mut r = u * v_t;
        if r.determinant() < 0.0 {
            r = -r;
        }
        let cam = Camera { f, cx, cy, r: to_m3(&r), t: [t[0], t[1], t[2]] };
        if cam.center()[2] > 0.0 {
            return Ok(CameraEstimate { camera: cam, f_estimates });
        }
        lambda = -lambda; // 相機跑到地板下：換號
    }
    Err(GeomError::Degenerate("相機位置不合理"))
}

/// 多機位線性三角化（DLT）。回傳 3D 點與平均重投影誤差（像素）。
pub fn triangulate(views: &[(Camera, V2)]) -> Result<(V3, f64), GeomError> {
    if views.len() < 2 {
        return Err(GeomError::TooFewPoints { need: 2, got: views.len() });
    }
    if views.iter().any(|(cam, px)| px.iter().any(|v| !v.is_finite()) || cam.projection().iter().flatten().any(|v| !v.is_finite())) {
        return Err(GeomError::Degenerate("座標或相機參數含無效數值（NaN 或無限大）"));
    }
    let mut a = DMatrix::<f64>::zeros(2 * views.len(), 4);
    for (i, (cam, px)) in views.iter().enumerate() {
        let p = cam.projection();
        for j in 0..4 {
            a[(2 * i, j)] = px[0] * p[2][j] - p[0][j];
            a[(2 * i + 1, j)] = px[1] * p[2][j] - p[1][j];
        }
    }
    let svd = a.svd(false, true);
    let v_t = svd.v_t.ok_or(GeomError::Degenerate("SVD 失敗"))?;
    let (imin, _) = svd
        .singular_values
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
        .ok_or(GeomError::Degenerate("沒有奇異值"))?;
    let x = v_t.row(imin);
    if x[3].abs() < 1e-12 {
        return Err(GeomError::Degenerate("點在無窮遠"));
    }
    let p = [x[0] / x[3], x[1] / x[3], x[2] / x[3]];
    let mut s = 0.0;
    for (cam, px) in views {
        match cam.project(p) {
            Obs::Seen(q) => s += ((q[0] - px[0]).powi(2) + (q[1] - px[1]).powi(2)).sqrt(),
            Obs::Unseen(_) => return Err(GeomError::Degenerate("三角化的點在某支相機後方")),
        }
    }
    Ok((p, s / views.len() as f64))
}

/// 三角化的幾何可信度。重投影誤差小不代表深度準：兩支相機的視線幾乎平行（或正對面、在同一直線上）時，
/// 沿視線方向差很多，投影回去的像素誤差仍然很小。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RayGeometry {
    /// 有效視線夾角（度，0–90）：所有機位兩兩取 sin 最大的那一對；0 或 180 度都等於量不出深度
    pub parallax_deg: f64,
    /// 深度方向的誤差估計（公尺）：像素誤差 `sigma_px` 下，最近那支相機的橫向誤差 ÷ sin(夾角)
    pub depth_sigma_m: f64,
}

pub fn ray_geometry(views: &[(Camera, V2)], p: V3, sigma_px: f64) -> RayGeometry {
    let rays: Vec<(V3, f64)> = views
        .iter()
        .filter_map(|(c, _)| {
            let d = sub3(p, c.center());
            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            (len > 1e-9 && c.f > 0.0).then(|| ([d[0] / len, d[1] / len, d[2] / len], len * sigma_px / c.f))
        })
        .collect();
    let mut best_sin = 0.0f64;
    for i in 0..rays.len() {
        for j in i + 1..rays.len() {
            let x = cross3(rays[i].0, rays[j].0);
            best_sin = best_sin.max((x[0] * x[0] + x[1] * x[1] + x[2] * x[2]).sqrt().min(1.0));
        }
    }
    let lateral = rays.iter().map(|r| r.1).fold(f64::INFINITY, f64::min);
    RayGeometry {
        parallax_deg: best_sin.asin().to_degrees(),
        depth_sigma_m: if best_sin > 1e-9 { lateral / best_sin } else { f64::INFINITY },
    }
}

/// 動作平面朝向鏡頭的程度：1＝正對（2D 角度可信），0＝側對成一條線（量不準）。
pub fn plane_facing(cam_center: V3, point: V3, plane_normal: V3) -> Option<f64> {
    let view = normalize3(sub3(cam_center, point))?;
    let n = normalize3(plane_normal)?;
    Some(dot3(view, n).abs())
}

/// 朝水平方向 `dir` 移動時的矢狀面法向量（矢狀面包含移動方向與鉛直方向）。
pub fn sagittal_normal(dir: V3) -> Option<V3> {
    normalize3(cross3([dir[0], dir[1], 0.0], [0.0, 0.0, 1.0]))
}

/// 把 `from_m3` 公開給需要 nalgebra 的外掛。
pub fn to_nalgebra(m: &M3) -> Matrix3<f64> {
    from_m3(m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::court::{CourtPoint, ALL_POINTS};

    fn demo_camera() -> Camera {
        Camera::look_at([0.0, -12.5, 5.0], [0.0, 0.0, 0.0], 1200.0, 1920, 1080).unwrap()
    }

    /// NaN 或無限大進到 SVD 會無窮迴圈（以前探針要逾時殺掉）；現在要馬上回錯誤。
    #[test]
    fn non_finite_input_is_rejected_quickly() {
        let src = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let mut dst = [[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]];
        dst[2][0] = f64::NAN;
        assert!(Homography::fit(&src, &dst).is_err());
        dst[2][0] = f64::INFINITY;
        assert!(Homography::fit(&src, &dst).is_err());
        let cam = demo_camera();
        let ok = cam.project([0.0, 0.0, 1.0]).get().unwrap();
        assert!(triangulate(&[(cam, ok), (cam, [f64::NAN, 3.0])]).is_err());
    }

    #[test]
    fn homography_recovers_projection() {
        let cam = demo_camera();
        let floor: Vec<CourtPoint> = ALL_POINTS.iter().copied().filter(|p| p.on_floor()).collect();
        let src: Vec<V2> = floor.iter().map(|p| [p.position()[0], p.position()[1]]).collect();
        let dst: Vec<V2> = floor.iter().map(|p| cam.project(p.position()).get().unwrap()).collect();
        let h = Homography::fit(&src, &dst).unwrap();
        assert!(h.rmse(&src, &dst) < 1e-6);
        let inv = h.inverse().unwrap();
        let back = inv.apply(dst[3]).unwrap();
        assert!((back[0] - src[3][0]).abs() < 1e-6 && (back[1] - src[3][1]).abs() < 1e-6);
    }

    #[test]
    fn four_points_are_enough() {
        let cam = demo_camera();
        let src: Vec<V2> = bm_core::court::CORNER_ORDER.iter().map(|p| [p.position()[0], p.position()[1]]).collect();
        let dst: Vec<V2> = bm_core::court::CORNER_ORDER.iter().map(|p| cam.project(p.position()).get().unwrap()).collect();
        let h = Homography::fit(&src, &dst).unwrap();
        let mid = h.apply([0.0, 0.0]).unwrap();
        let truth = cam.project([0.0, 0.0, 0.0]).get().unwrap();
        assert!((mid[0] - truth[0]).abs() < 1e-6 && (mid[1] - truth[1]).abs() < 1e-6);
    }

    #[test]
    fn camera_from_homography_recovers_focal_and_center() {
        let cam = demo_camera();
        let src: Vec<V2> = bm_core::court::CORNER_ORDER.iter().map(|p| [p.position()[0], p.position()[1]]).collect();
        let dst: Vec<V2> = bm_core::court::CORNER_ORDER.iter().map(|p| cam.project(p.position()).get().unwrap()).collect();
        let h = Homography::fit(&src, &dst).unwrap();
        let est = camera_from_court_homography(&h, 1920, 1080).unwrap();
        assert!((est.camera.f - 1200.0).abs() < 1.0, "f={}", est.camera.f);
        let c = est.camera.center();
        assert!((c[0]).abs() < 0.01 && (c[1] + 12.5).abs() < 0.01 && (c[2] - 5.0).abs() < 0.01, "c={c:?}");
    }

    #[test]
    fn nearly_parallel_cameras_are_flagged_even_with_small_pixel_error() {
        // 兩支相機並排只差 30 公分，看 10 公尺外的點：像素誤差 1 px 就讓深度差很多，重投影誤差卻很小
        let target = [0.0, 0.0, 1.0];
        let a = Camera::look_at([0.0, -10.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let b = Camera::look_at([0.3, -10.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let pa = a.project(target).get().unwrap();
        let pb = b.project(target).get().unwrap();
        let views = vec![(a, [pa[0] + 1.0, pa[1]]), (b, pb)];
        let (p, err) = triangulate(&views).unwrap();
        let g = ray_geometry(&views, p, 1.0);
        assert!(err < 2.0, "重投影誤差很小：{err}");
        assert!((p[1] - target[1]).abs() > 0.15, "深度其實差很多：{p:?}");
        assert!(g.parallax_deg < 5.0 && g.depth_sigma_m > 0.15, "{g:?}");
        // 從側面看的第二支相機：夾角大、深度誤差小
        let c = Camera::look_at([10.0, 0.0, 1.5], target, 1500.0, 1920, 1080).unwrap();
        let pc = c.project(target).get().unwrap();
        let g2 = ray_geometry(&[(a, pa), (c, pc)], target, 1.0);
        assert!(g2.parallax_deg > 80.0 && g2.depth_sigma_m < 0.02, "{g2:?}");
        // 正對面、同一直線：一樣量不出深度
        let d = Camera::look_at([0.0, 10.0, 1.0], target, 1500.0, 1920, 1080).unwrap();
        let g3 = ray_geometry(&[(Camera::look_at([0.0, -10.0, 1.0], target, 1500.0, 1920, 1080).unwrap(), [960.0, 540.0]), (d, [960.0, 540.0])], target, 1.0);
        assert!(g3.parallax_deg < 1.0, "{g3:?}");
    }

    #[test]
    fn triangulation_two_views() {
        let a = demo_camera();
        let b = Camera::look_at([9.0, -2.0, 2.5], [0.0, -2.0, 1.0], 1100.0, 1920, 1080).unwrap();
        let x = [0.4, -3.0, 1.1];
        let (p, err) = triangulate(&[(a, a.project(x).get().unwrap()), (b, b.project(x).get().unwrap())]).unwrap();
        assert!(err < 1e-6);
        assert!((p[0] - x[0]).abs() < 1e-6 && (p[1] - x[1]).abs() < 1e-6 && (p[2] - x[2]).abs() < 1e-6);
    }

    #[test]
    fn lunge_toward_net_is_edge_on_from_behind() {
        let cam = demo_camera();
        let n = sagittal_normal([0.0, 1.0, 0.0]).unwrap(); // 往網前（+y）跨步
        let facing = plane_facing(cam.center(), [0.0, -3.0, 0.5], n).unwrap();
        assert!(facing < 0.05, "從後方看往網前的弓步，矢狀面幾乎側對：{facing}");
        let side = Camera::look_at([9.0, -3.0, 1.5], [0.0, -3.0, 0.5], 1100.0, 1920, 1080).unwrap();
        assert!(plane_facing(side.center(), [0.0, -3.0, 0.5], n).unwrap() > 0.95);
    }
}
