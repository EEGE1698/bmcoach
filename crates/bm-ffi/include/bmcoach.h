/*
 * bmcoach.h — 羽球 AI 教練核心運算的 C 介面
 *
 * 連結：libbm_ffi.so / bm_ffi.dll / libbm_ffi.dylib（動態）或 libbm_ffi.a（靜態）
 * 建置：cargo build --release -p bm-ffi
 *
 * 慣例：
 *   - 回傳 int：0 成功、負值失敗；失敗原因用 bm_last_error() 取得（UTF-8，同一執行緒內有效）
 *   - 回傳 char* 的函式，用完要 bm_string_free() 釋放
 *   - 座標單位：球場座標是公尺（原點在球場中心，x 往右、y 往遠端）；畫面座標是像素
 */
#ifndef BMCOACH_H
#define BMCOACH_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BM_OK           0
#define BM_ERR_ARG     -1
#define BM_ERR_COMPUTE -2
#define BM_ERR_PANIC   -3

/* 函式庫版本（靜態字串，不必釋放） */
const char *bm_version(void);

/* 最近一次錯誤的說明 */
const char *bm_last_error(void);

/*
 * 由 n (>=4) 組對應點求單應矩陣（正規化 DLT）。
 * src、dst：各 2n 個 double（x0,y0,x1,y1,...）
 * out9：9 個 double，列優先；out_rmse：重投影誤差（像素），可為 NULL
 */
int bm_homography_fit(const double *src, const double *dst, size_t n, double *out9, double *out_rmse);

/*
 * 用擊球聲估計兩段錄音的時間差（秒）：同一事件在 B 的時間減在 A 的時間。
 * a、b：單聲道 float 樣本（同取樣率）；max_lag_s：最多搜尋幾秒的差距
 * out_offset_s、out_confidence（0–1）可為 NULL
 */
int bm_sync_offset(const float *a, size_t na, const float *b, size_t nb,
                   uint32_t sample_rate, double max_lag_s,
                   double *out_offset_s, double *out_confidence);

/*
 * 證據等級（觀察／疑似／確認）。輸入 JSON，回傳 JSON（失敗回傳 NULL）。
 *   evidence_json 例：{"claim":{"type":"rate_above","k_bad":9,"n_seen":12,"p0":0.2},"n_unseen":0,"is_risk":false}
 *                     {"claim":{"type":"consistent","k_consistent":7,"n_seen":8,"effect_ratio":3.1}}
 *   elements_json 例：{"situation":true,"measurement":true,"causality":true,"cue":true,"practice":true,"target":true,"clips":5}
 *   policy_json   ：NULL＝預設門檻
 *   回傳例：{"tier":"confirmed","notes_zh":[]}
 */
char *bm_assign_tier_json(const char *evidence_json, const char *elements_json, const char *policy_json);

/* 釋放本函式庫回傳的字串（NULL 可以） */
void bm_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* BMCOACH_H */
