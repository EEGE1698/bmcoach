/* C 煙霧測試：確認標頭、連結與基本呼叫都正確。 */
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "bmcoach.h"

static int failures = 0;
#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "失敗：%s（%s）\n", msg, bm_last_error()); failures++; } else { printf("通過：%s\n", msg); } } while (0)

int main(void) {
    printf("bmcoach %s\n", bm_version());

    /* 單應：單位正方形 → 放大 20 倍再平移 10 */
    double src[8] = {0, 0, 1, 0, 1, 1, 0, 1};
    double dst[8] = {10, 10, 30, 10, 30, 30, 10, 30};
    double h[9], rmse = -1;
    CHECK(bm_homography_fit(src, dst, 4, h, &rmse) == BM_OK, "單應矩陣");
    CHECK(fabs(h[0] / h[8] - 20.0) < 1e-6 && fabs(h[2] / h[8] - 10.0) < 1e-6, "單應矩陣數值");
    CHECK(bm_homography_fit(src, dst, 3, h, NULL) == BM_ERR_ARG, "點太少要回報錯誤");
    CHECK(strlen(bm_last_error()) > 0, "錯誤訊息");

    /* 聲音對時：B 比 A 晚 0.25 秒聽到同樣的擊球聲 */
    const uint32_t sr = 16000;
    const size_t n = sr * 6;
    float *a = calloc(n, sizeof(float)), *b = calloc(n, sizeof(float));
    double clicks[] = {0.8, 1.9, 2.6, 3.7, 4.4};
    unsigned seed = 7;
    for (size_t i = 0; i < n; i++) {
        seed = seed * 1103515245u + 12345u;
        float noise = ((seed >> 16) & 0x7fff) / 32768.0f - 0.5f;
        a[i] = 0.01f * noise;
        b[i] = 0.01f * noise;
    }
    for (int k = 0; k < 5; k++) {
        size_t sa = (size_t)(clicks[k] * sr), sb = (size_t)((clicks[k] + 0.25) * sr);
        for (size_t i = 0; i < 200; i++) {
            float v = expf(-(float)i / 40.0f) * ((i % 2) ? 0.6f : -0.6f);
            if (sa + i < n) a[sa + i] += v;
            if (sb + i < n) b[sb + i] += v;
        }
    }
    double off = 0, conf = 0;
    CHECK(bm_sync_offset(a, n, b, n, sr, 1.0, &off, &conf) == BM_OK, "聲音對時");
    printf("      時間差 %.4f 秒、可信度 %.2f\n", off, conf);
    CHECK(fabs(off - 0.25) < 0.002, "時間差誤差 < 2 ms");
    free(a);
    free(b);

    /* 證據等級 */
    char *t = bm_assign_tier_json(
        "{\"claim\":{\"type\":\"rate_above\",\"k_bad\":9,\"n_seen\":12,\"p0\":0.2},\"n_unseen\":0,\"is_risk\":false}",
        "{\"situation\":true,\"measurement\":true,\"causality\":true,\"cue\":true,\"practice\":true,\"target\":true,\"clips\":5}",
        NULL);
    CHECK(t != NULL && strstr(t, "confirmed") != NULL, "證據等級＝確認級");
    if (t) printf("      %s\n", t);
    bm_string_free(t);
    CHECK(bm_assign_tier_json("{壞掉", "{}", NULL) == NULL, "壞掉的 JSON 要回報錯誤");

    if (failures) { fprintf(stderr, "%d 項失敗\n", failures); return 1; }
    printf("全部通過\n");
    return 0;
}
