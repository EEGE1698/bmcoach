//! C ABI（標頭：`include/bmcoach.h`）。
//!
//! 慣例：
//! - 回傳 `int`：0 成功、負值失敗；失敗原因用 `bm_last_error()` 取得（同一執行緒內有效）
//! - 回傳字串（`char*`）的函式，呼叫端用完要 `bm_string_free()` 釋放
//! - 不會 panic 穿過 C 邊界：內部錯誤一律轉成錯誤碼

use bm_core::evidence::{assign_tier, Elements, Evidence, TierPolicy};
use bm_geom::Homography;
use std::cell::RefCell;
use std::ffi::{c_char, c_int, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub const BM_OK: c_int = 0;
pub const BM_ERR_ARG: c_int = -1;
pub const BM_ERR_COMPUTE: c_int = -2;
pub const BM_ERR_PANIC: c_int = -3;

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_error(msg: impl Into<String>) {
    let s = msg.into().replace('\0', " ");
    LAST_ERROR.with(|e| *e.borrow_mut() = CString::new(s).unwrap_or_default());
}

fn guard(f: impl FnOnce() -> Result<(), (c_int, String)>) -> c_int {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => BM_OK,
        Ok(Err((code, msg))) => {
            set_error(msg);
            code
        }
        Err(_) => {
            set_error("內部錯誤（panic）");
            BM_ERR_PANIC
        }
    }
}

static VERSION: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// 函式庫版本（靜態字串，不必釋放）。
#[no_mangle]
pub extern "C" fn bm_version() -> *const c_char {
    VERSION.as_ptr() as *const c_char
}

/// 最近一次錯誤的說明（UTF-8；同一執行緒內有效，下一次呼叫前不會變）。
#[no_mangle]
pub extern "C" fn bm_last_error() -> *const c_char {
    LAST_ERROR.with(|e| e.borrow().as_ptr())
}

/// 對應點最多幾組、聲音最多幾個取樣（超過就是呼叫端給錯長度，不去讀那麼大一塊記憶體）
const MAX_POINTS: usize = 1_000_000;
const MAX_SAMPLES: usize = 2_000_000_000;

/// 呼叫端給的陣列：不能是空指標、要對齊、長度乘上大小不能溢位，也不能超過上限。
///
/// # Safety
/// `p` 指向至少 `len` 個 `T`（這是呼叫端的責任；這裡只擋得掉看得出來的錯）。
unsafe fn input_slice<'a, T>(p: *const T, len: usize, max: usize, what: &str) -> Result<&'a [T], (c_int, String)> {
    if p.is_null() {
        return Err((BM_ERR_ARG, format!("{what} 是空指標")));
    }
    if (p as usize) % std::mem::align_of::<T>() != 0 {
        return Err((BM_ERR_ARG, format!("{what} 的位址沒有對齊")));
    }
    if len > max || len.checked_mul(std::mem::size_of::<T>()).is_none_or(|b| b > isize::MAX as usize) {
        return Err((BM_ERR_ARG, format!("{what} 長度不合理（{len}）")));
    }
    Ok(std::slice::from_raw_parts(p, len))
}

/// 兩塊記憶體有沒有重疊（輸出不能寫到輸入上）
fn overlaps<T, U>(a: *const T, na: usize, b: *const U, nb: usize) -> bool {
    let (a0, b0) = (a as usize, b as usize);
    let a1 = a0.saturating_add(na.saturating_mul(std::mem::size_of::<T>()));
    let b1 = b0.saturating_add(nb.saturating_mul(std::mem::size_of::<U>()));
    a0 < b1 && b0 < a1
}

/// 由 n 組對應點（src → dst，各為 x,y 交錯的 2n 個 double）求單應矩陣，輸出 9 個 double（列優先）。
///
/// # Safety
/// `src`、`dst` 必須指向至少 `2*n` 個 double；`out9` 必須指向至少 9 個 double，且不能和輸入重疊。
/// 空指標、沒對齊、長度溢位或超過一百萬組、輸出和輸入重疊都會回傳參數錯誤。
#[no_mangle]
pub unsafe extern "C" fn bm_homography_fit(src: *const f64, dst: *const f64, n: usize, out9: *mut f64, out_rmse: *mut f64) -> c_int {
    guard(|| {
        if out9.is_null() || n < 4 {
            return Err((BM_ERR_ARG, "需要至少 4 組對應點，指標不能是空的".into()));
        }
        let len = n.checked_mul(2).ok_or((BM_ERR_ARG, format!("對應點數不合理（{n}）")))?;
        let s = input_slice(src, len, 2 * MAX_POINTS, "src")?;
        let d = input_slice(dst, len, 2 * MAX_POINTS, "dst")?;
        if (out9 as usize) % std::mem::align_of::<f64>() != 0 || overlaps(out9, 9, src, len) || overlaps(out9, 9, dst, len) {
            return Err((BM_ERR_ARG, "out9 沒對齊或和輸入重疊".into()));
        }
        if !out_rmse.is_null() && (overlaps(out_rmse, 1, out9, 9) || overlaps(out_rmse, 1, src, len) || overlaps(out_rmse, 1, dst, len)) {
            return Err((BM_ERR_ARG, "out_rmse 和其他陣列重疊".into()));
        }
        let sp: Vec<[f64; 2]> = s.chunks(2).map(|c| [c[0], c[1]]).collect();
        let dp: Vec<[f64; 2]> = d.chunks(2).map(|c| [c[0], c[1]]).collect();
        let h = Homography::fit(&sp, &dp).map_err(|e| (BM_ERR_COMPUTE, format!("{e:?}")))?;
        let out = std::slice::from_raw_parts_mut(out9, 9);
        for r in 0..3 {
            for c in 0..3 {
                out[r * 3 + c] = h.m[r][c];
            }
        }
        if !out_rmse.is_null() {
            *out_rmse = h.rmse(&sp, &dp);
        }
        Ok(())
    })
}

/// 用擊球聲估計兩段錄音的時間差：同一事件在 B 的時間減在 A 的時間（秒）。
///
/// # Safety
/// `a` 指向 `na` 個 float、`b` 指向 `nb` 個 float（單聲道、同取樣率）；輸出指標可為 NULL。
/// 空指標、沒對齊、超過二十億個取樣、`max_lag_s` 不是正的有限值都會回傳參數錯誤。
#[no_mangle]
pub unsafe extern "C" fn bm_sync_offset(
    a: *const f32,
    na: usize,
    b: *const f32,
    nb: usize,
    sample_rate: u32,
    max_lag_s: f64,
    out_offset_s: *mut f64,
    out_confidence: *mut f64,
) -> c_int {
    guard(|| {
        if sample_rate == 0 || !(max_lag_s.is_finite() && max_lag_s > 0.0) {
            return Err((BM_ERR_ARG, "取樣率或最大時間差錯誤".into()));
        }
        let sa = input_slice(a, na, MAX_SAMPLES, "a")?;
        let sb = input_slice(b, nb, MAX_SAMPLES, "b")?;
        let est = bm_signal::sync::estimate_offset(sa, sb, sample_rate, max_lag_s).ok_or((BM_ERR_COMPUTE, "聲音太短或找不到可對齊的擊球聲".to_string()))?;
        if !out_offset_s.is_null() {
            *out_offset_s = est.offset_us / 1e6;
        }
        if !out_confidence.is_null() {
            *out_confidence = est.confidence;
        }
        Ok(())
    })
}

/// 證據等級：輸入 JSON（evidence、elements、可選 policy），回傳 JSON 字串（tier、notes_zh）。
/// 失敗回傳 NULL。回傳的字串要用 `bm_string_free` 釋放。
///
/// # Safety
/// 參數必須是以 NUL 結尾的 UTF-8 字串；`policy_json` 可為 NULL（用預設門檻）。
#[no_mangle]
pub unsafe extern "C" fn bm_assign_tier_json(evidence_json: *const c_char, elements_json: *const c_char, policy_json: *const c_char) -> *mut c_char {
    let mut out: *mut c_char = std::ptr::null_mut();
    let code = guard(|| {
        let read = |p: *const c_char, what: &str| -> Result<String, (c_int, String)> {
            if p.is_null() {
                return Err((BM_ERR_ARG, format!("{what} 是空指標")));
            }
            CStr::from_ptr(p).to_str().map(String::from).map_err(|_| (BM_ERR_ARG, format!("{what} 不是 UTF-8")))
        };
        let ev: Evidence = serde_json::from_str(&read(evidence_json, "evidence")?).map_err(|e| (BM_ERR_ARG, format!("evidence：{e}")))?;
        let el: Elements = serde_json::from_str(&read(elements_json, "elements")?).map_err(|e| (BM_ERR_ARG, format!("elements：{e}")))?;
        let policy: TierPolicy = if policy_json.is_null() {
            TierPolicy::default()
        } else {
            serde_json::from_str(&read(policy_json, "policy")?).map_err(|e| (BM_ERR_ARG, format!("policy：{e}")))?
        };
        let d = assign_tier(&ev, &el, &policy);
        let s = serde_json::to_string(&d).map_err(|e| (BM_ERR_COMPUTE, e.to_string()))?;
        out = CString::new(s).map_err(|e| (BM_ERR_COMPUTE, e.to_string()))?.into_raw();
        Ok(())
    });
    if code != BM_OK {
        return std::ptr::null_mut();
    }
    out
}

/// 釋放本函式庫回傳的字串（NULL 可以）。
///
/// # Safety
/// 只能傳入本函式庫回傳、還沒釋放過的指標。
#[no_mangle]
pub unsafe extern "C" fn bm_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homography_roundtrip() {
        let src = [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        let dst = [10.0, 10.0, 30.0, 10.0, 30.0, 30.0, 10.0, 30.0];
        let mut h = [0.0; 9];
        let mut rmse = -1.0;
        let rc = unsafe { bm_homography_fit(src.as_ptr(), dst.as_ptr(), 4, h.as_mut_ptr(), &mut rmse) };
        assert_eq!(rc, BM_OK);
        let w = h[8];
        assert!(((h[0] / w) - 20.0).abs() < 1e-6 && ((h[2] / w) - 10.0).abs() < 1e-6);
        assert!(rmse < 1e-6);
        let rc = unsafe { bm_homography_fit(src.as_ptr(), dst.as_ptr(), 3, h.as_mut_ptr(), std::ptr::null_mut()) };
        assert_eq!(rc, BM_ERR_ARG);
        let msg = unsafe { CStr::from_ptr(bm_last_error()) }.to_str().unwrap().to_string();
        assert!(msg.contains("4"), "{msg}");
    }

    #[test]
    fn bad_lengths_alignment_and_overlap_are_argument_errors_not_crashes() {
        let src = [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0];
        let dst = [10.0, 10.0, 30.0, 10.0, 30.0, 30.0, 10.0, 30.0];
        let mut h = [0.0; 9];
        // 長度乘 2 會溢位、或大到不合理：不去讀那塊記憶體
        for n in [usize::MAX / 2 + 1, MAX_POINTS + 1] {
            assert_eq!(unsafe { bm_homography_fit(src.as_ptr(), dst.as_ptr(), n, h.as_mut_ptr(), std::ptr::null_mut()) }, BM_ERR_ARG);
        }
        // 輸出寫到輸入上
        let mut both = [0.0f64; 16];
        both[..8].copy_from_slice(&src);
        let p = both.as_mut_ptr();
        assert_eq!(unsafe { bm_homography_fit(p, dst.as_ptr(), 4, p.wrapping_add(4), std::ptr::null_mut()) }, BM_ERR_ARG);
        // 沒對齊的指標
        let raw = [0u8; 80];
        let odd = raw.as_ptr().wrapping_add(1) as *const f64;
        assert_eq!(unsafe { bm_homography_fit(odd, dst.as_ptr(), 4, h.as_mut_ptr(), std::ptr::null_mut()) }, BM_ERR_ARG);
        // 聲音：時間差不是正的有限值、長度大到不合理
        let a = [0.0f32; 16];
        let mut off = 0.0;
        assert_eq!(unsafe { bm_sync_offset(a.as_ptr(), 16, a.as_ptr(), 16, 48000, f64::NAN, &mut off, std::ptr::null_mut()) }, BM_ERR_ARG);
        assert_eq!(unsafe { bm_sync_offset(a.as_ptr(), MAX_SAMPLES + 1, a.as_ptr(), 16, 48000, 1.0, &mut off, std::ptr::null_mut()) }, BM_ERR_ARG);
        assert_eq!(unsafe { bm_sync_offset(std::ptr::null(), 0, a.as_ptr(), 16, 48000, 1.0, &mut off, std::ptr::null_mut()) }, BM_ERR_ARG);
    }

    #[test]
    fn tier_json() {
        let ev = CString::new(r#"{"claim":{"type":"rate_above","k_bad":9,"n_seen":12,"p0":0.2},"n_unseen":0,"is_risk":false}"#).unwrap();
        let el = CString::new(r#"{"situation":true,"measurement":true,"causality":true,"cue":true,"practice":true,"target":true,"clips":5}"#).unwrap();
        let p = unsafe { bm_assign_tier_json(ev.as_ptr(), el.as_ptr(), std::ptr::null()) };
        assert!(!p.is_null(), "{}", unsafe { CStr::from_ptr(bm_last_error()) }.to_str().unwrap());
        let s = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
        unsafe { bm_string_free(p) };
        assert!(s.contains("confirmed"), "{s}");
    }
}
