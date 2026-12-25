#!/usr/bin/env python3
"""bmcoach 外掛：影片 → 全身骨架、球場角點、球（粗略）。

輸出感知資料格式 bmcoach.perception/0.1（見 docs/PERCEPTION_CONTRACT.md），之後由匯入外掛接手。

- 人：YOLOX-S 找人 → 在球場範圍內追蹤 → MediaPipe BlazePose（33 點，含腳跟、腳尖）
- 球場：白線偵測＋霍夫直線＋球場模型比對（失敗時可在介面上手動點四個角）
- 球：連續幀差找小亮點，粗略（可信度低；TrackNet 類模型之後可接）
- 模型：第一次使用時從 OpenCV Zoo（GitHub）下載，SHA-256 驗證後放進 <資料夾>/models
- Python 套件：缺 numpy／opencv／onnxruntime 時，自動建立 <資料夾>/envs/perception 並安裝

用法：
  perception.py --job job.json                      主程式呼叫（外掛協定）
  perception.py --video a.mp4 [--video b.mp4 …] --out 資料夾 [--device auto|cpu|cuda] [--skip-existing]
                                                    單獨執行（Colab 或其他電腦）：每支影片輸出 <影片名>.perception.jsonl
  perception.py --warmup ｜ --selftest-court 圖片

單獨執行和外掛用的是同一段程式，輸出格式完全一樣；表頭多寫影片身分（檔名、大小、頭尾雜湊），
回到本機匯入時用它把骨架配回原片（見 docs/PERCEPTION_CONTRACT.md「在其他裝置轉好的骨架」）。
"""
import hashlib
import json
import math
import os
import subprocess
import sys
import time

PLUGIN_ID = "perception"
PLUGIN_VERSION = "0.2.1"  # 跟 plugin.json 的 version 一致（測試會檢查）
REQUIREMENTS = ["numpy>=1.24", "opencv-python-headless>=4.8", "onnxruntime>=1.16"]
MODELS = {
    "yolox_s.onnx": (
        "https://media.githubusercontent.com/media/opencv/opencv_zoo/main/models/object_detection_yolox/object_detection_yolox_2022nov.onnx",
        "c5c2d13e59ae883e6af3b45daea64af4833a4951c92d116ec270d9ddbe998063",
        35858002,
    ),
    "blazepose.onnx": (
        "https://media.githubusercontent.com/media/opencv/opencv_zoo/main/models/pose_estimation_mediapipe/pose_estimation_mediapipe_2023mar.onnx",
        "9d89c599319a18fb7d2e28451a883476164543182bafca5f09eb2cf767ed2f3f",
        5557238,
    ),
}
# 球場（公尺，原點在球場中心，x 往右、y 往遠端）
HL, HW, SW, SS, LS = 6.70, 3.05, 2.59, 1.98, 5.94
COURT_LINES = [
    ((-HW, -HL), (HW, -HL)), ((-HW, HL), (HW, HL)),
    ((-HW, -LS), (HW, -LS)), ((-HW, LS), (HW, LS)),
    ((-HW, -SS), (HW, -SS)), ((-HW, SS), (HW, SS)),
    ((-HW, -HL), (-HW, HL)), ((HW, -HL), (HW, HL)),
    ((-SW, -HL), (-SW, HL)), ((SW, -HL), (SW, HL)),
    ((0.0, -HL), (0.0, -SS)), ((0.0, SS), (0.0, HL)),
]


# ── 影片身分：換裝置、換資料夾、改檔名都不變（只看內容） ─────────────
# 演算法（Rust 端 bm_core::contract::video_id 必須一模一樣）：
#   SHA-256( "bmcoach-video-id/1\n" + 檔案大小（十進位）+ "\n" + 前 1 MiB + 後 1 MiB )
#   檔案不超過 2 MiB 時整個檔案只算一次。結果寫成 "ht1:<64 個十六進位字>"。
VIDEO_ID_EDGE = 1 << 20


def video_identity(path):
    size = os.path.getsize(path)
    h = hashlib.sha256()
    h.update(b"bmcoach-video-id/1\n")
    h.update(str(size).encode("ascii") + b"\n")
    with open(path, "rb") as f:
        if size <= 2 * VIDEO_ID_EDGE:
            h.update(f.read())
        else:
            h.update(f.read(VIDEO_ID_EDGE))
            f.seek(size - VIDEO_ID_EDGE)
            h.update(f.read(VIDEO_ID_EDGE))
    return {"name": os.path.basename(path), "size_bytes": size, "id": "ht1:" + h.hexdigest()}


def read_header_and_end(path):
    """回傳 (表頭, 最後一行是否是 end 記錄)。讀不到或格式不對回 (None, False)。"""
    try:
        with open(path, "rb") as f:
            first = f.readline().decode("utf-8-sig").strip()
            f.seek(0, os.SEEK_END)
            size = f.tell()
            f.seek(max(0, size - 4096))
            tail = f.read().decode("utf-8", "replace").strip().splitlines()
        header = json.loads(first)
        if header.get("type") != "header":
            return None, False
        last = json.loads(tail[-1]) if tail else {}
        return header, last.get("type") == "end"
    except (OSError, ValueError):
        return None, False


def is_complete_output(jsonl_path, ident=None):
    """已經轉好的骨架：有 end 記錄（沒被中斷），而且（給了影片身分時）是同一支影片轉的。"""
    if not os.path.isfile(jsonl_path):
        return False
    header, ended = read_header_and_end(jsonl_path)
    if not header or not ended:
        return False
    return ident is None or (header.get("video") or {}).get("id") == ident["id"]


def home_dir():
    if os.environ.get("BMCOACH_HOME"):
        return os.environ["BMCOACH_HOME"]
    here = os.path.dirname(os.path.abspath(__file__))
    return os.path.join(os.path.expanduser("~"), "bmcoach") if not os.path.exists(os.path.join(here, "portable.txt")) else os.path.join(here, "data")


class Reporter:
    def __init__(self, out_dir):
        self.out_dir = out_dir
        self.last = 0.0

    def progress(self, frac, msg, force=False):
        now = time.time()
        if not self.out_dir:
            # 單獨執行：印在畫面上，一秒最多一行（不然每幀一行會洗版）
            if force or now - self.last >= 1.0:
                self.last = now
                print(f"[{frac * 100:5.1f}%] {msg}", file=sys.stderr, flush=True)
            return
        if not force and now - self.last < 0.5:
            return
        self.last = now
        try:
            with open(os.path.join(self.out_dir, "progress.json"), "w", encoding="utf-8") as f:
                json.dump({"frac": max(0.0, min(1.0, frac)), "message_zh": msg}, f, ensure_ascii=False)
        except OSError:
            pass


# ── 環境：缺套件就建專用環境 ──────────────────────────


def deps_ok():
    try:
        import cv2  # noqa: F401
        import numpy  # noqa: F401
        import onnxruntime  # noqa: F401
        return True
    except Exception:
        return False


def venv_python(env):
    for c in (os.path.join(env, "bin", "python3"), os.path.join(env, "bin", "python"), os.path.join(env, "Scripts", "python.exe")):
        if os.path.exists(c):
            return c
    return None


def ensure_env(rep):
    """回傳要用哪個 Python 跑；None＝現在這個就可以。"""
    if deps_ok():
        return None
    env = os.path.join(home_dir(), "envs", PLUGIN_ID)
    py = venv_python(env)
    if py and os.path.abspath(py) != os.path.abspath(sys.executable):
        return py
    rep.progress(0.01, "第一次使用：建立 Python 環境（numpy、OpenCV、onnxruntime），需要幾分鐘", force=True)
    os.makedirs(os.path.dirname(env), exist_ok=True)
    subprocess.check_call([sys.executable, "-m", "venv", env])
    py = venv_python(env)
    if not py:
        raise RuntimeError("建立 Python 環境失敗")
    subprocess.check_call([py, "-m", "pip", "install", "--disable-pip-version-check", "-q", *REQUIREMENTS])
    return py


# ── 模型：下載＋驗證 ─────────────────────────────


def model_dirs():
    here = os.path.dirname(os.path.abspath(__file__))
    dirs = [os.path.join(here, "models")]
    if os.environ.get("BMCOACH_MODELS"):
        dirs.insert(0, os.environ["BMCOACH_MODELS"])
    dirs.append(os.path.join(home_dir(), "models"))
    return dirs


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def ensure_models(rep):
    import urllib.request

    found = {}
    for name, (url, sha, size) in MODELS.items():
        for d in model_dirs():
            p = os.path.join(d, name)
            if os.path.exists(p) and os.path.getsize(p) == size and sha256_file(p) == sha:
                found[name] = p
                break
        if name in found:
            continue
        dest_dir = os.path.join(home_dir(), "models")
        os.makedirs(dest_dir, exist_ok=True)
        rep.progress(0.02, f"下載模型 {name}（{size / 1e6:.0f} MB，只需要一次）", force=True)
        data = bytearray()
        with urllib.request.urlopen(url, timeout=60) as r:
            while True:
                chunk = r.read(1 << 20)
                if not chunk:
                    break
                data.extend(chunk)
                rep.progress(0.02 + 0.03 * len(data) / size, f"下載模型 {name}：{len(data) / 1e6:.0f}／{size / 1e6:.0f} MB")
        if len(data) != size or hashlib.sha256(data).hexdigest() != sha:
            raise RuntimeError(f"模型 {name} 驗證失敗（大小或 SHA-256 不符），沒有存檔")
        p = os.path.join(dest_dir, name)
        with open(p, "wb") as f:
            f.write(data)
        found[name] = p
    return found


# ── 球場偵測 ─────────────────────────────────


def white_mask(img):
    import cv2
    import numpy as np

    hls = cv2.cvtColor(img, cv2.COLOR_BGR2HLS)
    light, sat = hls[..., 1], hls[..., 2]
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    k = max(9, (min(img.shape[:2]) // 50) | 1)
    top = cv2.morphologyEx(gray, cv2.MORPH_TOPHAT, cv2.getStructuringElement(cv2.MORPH_RECT, (k, k)))
    return ((light > 140) & (sat < 110) & (top > 18)).astype(np.uint8) * 255


def line_clusters(mask):
    """霍夫直線 → 合併成無限長直線 (a, b, c)：ax + by + c = 0，回傳 [(線, 總長, 角度, 中點)]。
    文字、看板（線旁邊白點很多）會被排除，只留細長、乾淨的線。"""
    import cv2
    import numpy as np

    h, w = mask.shape
    segs = cv2.HoughLinesP(mask, 1, np.pi / 360, threshold=50, minLineLength=int(min(w, h) * 0.08), maxLineGap=12)
    if segs is None:
        return []
    clusters = []
    merge_px = max(3.0, 0.005 * min(w, h))  # 太大會把單打、雙打邊線（遠端只差幾個像素）併成一條
    for x1, y1, x2, y2 in segs.reshape(-1, 4).astype(float):
        dx, dy = x2 - x1, y2 - y1
        length = math.hypot(dx, dy)
        if length < 1:
            continue
        a, b = -dy / length, dx / length
        c = -(a * x1 + b * y1)
        ang = math.degrees(math.atan2(dy, dx)) % 180.0
        for cl in clusters:
            d_ang = min(abs(cl["ang"] - ang), 180 - abs(cl["ang"] - ang))
            mx, my = (x1 + x2) / 2, (y1 + y2) / 2
            if d_ang < 2.5 and abs(cl["a"] * mx + cl["b"] * my + cl["c"]) < merge_px:
                cl["len"] += length
                cl["pts"] += [(x1, y1), (x2, y2)]
                break
        else:
            clusters.append({"a": a, "b": b, "c": c, "ang": ang, "len": length, "pts": [(x1, y1), (x2, y2)]})
    out = []
    for cl in clusters:
        pts = np.array(cl["pts"])
        m = pts.mean(axis=0)
        _, _, vt = np.linalg.svd(pts - m)
        d = vt[0]
        a, b = -d[1], d[0]
        c = -(a * m[0] + b * m[1])
        # 線兩側 6–9 px 的帶狀區域：零零散散的白點多＝文字或看板。
        # 某一側整排都是白的，是旁邊另一條平行線（遠端的單打、雙打邊線），不算。
        proj = (pts - m) @ d
        ts = np.linspace(proj.min(), proj.max(), 60)
        offs = (0.0, 6.0, -6.0, 9.0, -9.0)
        hit = dict.fromkeys(offs, 0)
        for t in ts:
            x, y = m + d * t
            for off in offs:
                xx, yy = int(round(x + a * off)), int(round(y + b * off))
                if 0 <= xx < w and 0 <= yy < h and mask[yy, xx] > 0:
                    hit[off] += 1
        side = sum(v for o, v in hit.items() if o != 0.0 and v < 0.75 * len(ts))
        if hit[0.0] == 0 or side / (4.0 * len(ts)) > 0.25:
            continue
        out.append(((a, b, c), cl["len"], math.degrees(math.atan2(d[1], d[0])) % 180.0, (float(m[0]), float(m[1]))))
    out.sort(key=lambda x: -x[1])
    return out


def intersect(l1, l2):
    a1, b1, c1 = l1
    a2, b2, c2 = l2
    det = a1 * b2 - a2 * b1
    if abs(det) < 1e-9:
        return None
    return ((b1 * c2 - b2 * c1) / det, (a2 * c1 - a1 * c2) / det)


def homography(src, dst):
    import cv2
    import numpy as np

    h, _ = cv2.findHomography(np.array(src, dtype=np.float64), np.array(dst, dtype=np.float64), 0)
    return h


def project(h, pts):
    import numpy as np

    p = np.c_[np.asarray(pts, dtype=np.float64), np.ones(len(pts))] @ h.T
    return p[:, :2] / p[:, 2:3]


def court_crossings():
    """每條球場線上，跟其他線交叉（或端點）的位置（沿線的座標）。"""
    out = []
    for (x1, y1), (x2, y2) in COURT_LINES:
        pos = set()
        for (u1, v1), (u2, v2) in COURT_LINES:
            if x1 == x2 and v1 == v2:  # 直線 x=x1，橫線 y=v1
                if min(u1, u2) - 1e-9 <= x1 <= max(u1, u2) + 1e-9 and min(y1, y2) - 1e-9 <= v1 <= max(y1, y2) + 1e-9:
                    pos.add(round(v1, 4))
            elif y1 == y2 and u1 == u2:
                if min(v1, v2) - 1e-9 <= y1 <= max(v1, v2) + 1e-9 and min(x1, x2) - 1e-9 <= u1 <= max(x1, x2) + 1e-9:
                    pos.add(round(u1, 4))
        pos.update({round(y1 if x1 == x2 else x1, 4), round(y2 if x1 == x2 else x2, 4)})
        out.append(sorted(pos))
    return out


def court_samples(n=24, off_fracs=(0.25, 0.5, 0.75)):
    """球場線上的取樣點（線上應該是白的），以及線段中間、遠離交叉處的點（線的兩旁應該不是白的）。
    回傳 dict：on / on_dir 是 (N, 2)，off / off_dir 是 (M, 2)。"""
    import numpy as np

    on, on_dir, off, off_dir = [], [], [], []
    for ((x1, y1), (x2, y2)), cross in zip(COURT_LINES, court_crossings()):
        d = np.array([x2 - x1, y2 - y1], float)
        d /= np.linalg.norm(d)
        for t in np.linspace(0, 1, n):
            on.append((x1 + (x2 - x1) * t, y1 + (y2 - y1) * t))
            on_dir.append(d)
        vertical = x1 == x2
        for a, b in zip(cross, cross[1:]):
            if b - a < 0.6:  # 太短的一段（單雙打邊線之間）兩旁就是別的線
                continue
            for f in off_fracs:
                q = a + (b - a) * f
                off.append((x1, q) if vertical else (q, y1))
                off_dir.append(d)
    return {"on": np.array(on), "on_dir": np.array(on_dir), "off": np.array(off), "off_dir": np.array(off_dir)}


def court_score(h, dil, samples):
    import numpy as np

    if h is None or not np.all(np.isfinite(h)):
        return -1.0
    return float(court_score_many(np.asarray(h, float)[None], dil, samples)[0])


def court_score_many(hs, dil, samples):
    """一次替 M 個單應矩陣打分（hs 是 (M, 3, 3)），回傳 (M,)。

    分數 =（線上是白的比例 − 線兩旁也是白的比例）× 畫面內比例的折扣。
    減掉兩旁是為了不讓「到處都白」的畫面（雜訊、白色看板）拿高分。整個球場要在地平線同一側（齊次座標同號）。"""
    import numpy as np

    hh, ww = dil.shape
    delta = max(8.0, 0.011 * min(hh, ww))

    def proj(pts):
        q = np.einsum("mij,nj->mni", hs, np.c_[pts, np.ones(len(pts))])
        z = q[..., 2]
        ok = np.abs(z) > 1e-12
        zs = np.where(ok, z, 1.0)
        return q[..., 0] / zs, q[..., 1] / zs, z, ok

    def look(x, y, valid):
        inside = valid & np.isfinite(x) & np.isfinite(y) & (x >= 0) & (x < ww) & (y >= 0) & (y < hh)
        xi = np.where(inside, x, 0).astype(np.int64)
        yi = np.where(inside, y, 0).astype(np.int64)
        return (dil[yi, xi] > 0) & inside, inside

    x, y, z, ok = proj(samples["on"])
    same_side = ((z > 1e-12) | ~ok).all(axis=1) & ok.all(axis=1) | ((z < -1e-12) | ~ok).all(axis=1) & ok.all(axis=1)
    hits, inside = look(x, y, ok)
    n_in = inside.sum(axis=1)
    frac = n_in / float(len(samples["on"]))
    on = hits.sum(axis=1) / np.maximum(n_in, 1)

    # 線兩旁：畫面上的法線方向 = 單應矩陣在該點的雅可比 × 線的方向，轉 90°
    ox, oy, oz, ook = proj(samples["off"])
    d = samples["off_dir"]
    u = np.einsum("mij,nj->mni", hs[:, :2, :2], d)
    wv = np.einsum("mj,nj->mn", hs[:, 2, :2], d)
    tx = u[..., 0] - ox * wv
    ty = u[..., 1] - oy * wv
    tn = np.hypot(tx, ty)
    tn = np.where(tn > 1e-12, tn, 1.0)
    nx, ny = -ty / tn, tx / tn
    off_hits, off_n = 0, 0
    for sgn in (1.0, -1.0):
        hh2, ins2 = look(ox + sgn * delta * nx, oy + sgn * delta * ny, ook)
        off_hits = off_hits + hh2.sum(axis=1)
        off_n = off_n + ins2.sum(axis=1)
    off = off_hits / np.maximum(off_n, 1)

    sc = (on - off) * np.minimum(1.0, frac / 0.85)
    return np.where(same_side & (frac >= 0.6), sc, -1.0)


def vp_families(lines, w, h, tol_deg=2.5, cap=20):
    """把直線分成兩族：球場上互相平行的線，在畫面裡會交於同一個消失點（可能在無限遠）。
    回傳 [(族, 依消失點排序後的線), ...] 兩族，每族至少兩條；分不出來回傳 None。

    不用「平的／斜的」角度門檻分：側面機位時底線斜 30° 左右，會跟邊線分在同一族。
    同一族內依「繞消失點的角度」排序，順序跟球場上的位置單調對應（列舉時才不會漏掉正確的對應）。"""
    import numpy as np

    s = float(max(w, h))
    items = []
    for (a, b, c), length, _ang, mid in lines[:cap]:
        items.append((np.array([a, b, (c + a * w / 2 + b * h / 2) / s]), float(length),
                      np.array([(mid[0] - w / 2) / s, (mid[1] - h / 2) / s])))
    sin_tol = math.sin(math.radians(tol_deg))

    def toward(v, m):
        if abs(v[2]) > 1e-12:
            return v[:2] / v[2] - m
        return v[:2]

    def consistent(v, k):
        L, _, m = items[k]
        u = toward(v, m)
        n = math.hypot(u[0], u[1])
        if n < 1e-9:
            return True
        return abs(L[1] * u[1] + L[0] * u[0]) / n < sin_tol  # 方向 (b, -a) 與 u 的夾角

    def best_vp(idx):
        best = (0.0, None, [])
        for ii in range(len(idx)):
            for jj in range(ii + 1, len(idx)):
                v = np.cross(items[idx[ii]][0], items[idx[jj]][0])
                nv = np.linalg.norm(v)
                if nv < 1e-12:
                    continue
                v = v / nv
                inl = [k for k in idx if consistent(v, k)]
                sc = sum(items[k][1] for k in inl)
                if len(inl) >= 2 and sc > best[0]:
                    best = (sc, v, inl)
        if best[1] is None:
            return None
        # 用整族重新估消失點（最小平方）
        _, _, vt = np.linalg.svd(np.array([items[k][0] for k in best[2]]))
        return vt[-1], best[2]

    def ordered(v, idx):
        mids = [items[k][2] for k in idx]
        if abs(v[2]) > 1e-6:
            p = v[:2] / v[2]
            dirs = [(m - p) / max(np.linalg.norm(m - p), 1e-12) for m in mids]
            mean = np.sum(dirs, axis=0)
            if np.linalg.norm(mean) < 1e-9:
                mean = dirs[0]
            keys = [math.atan2(mean[0] * d[1] - mean[1] * d[0], mean @ d) for d in dirs]
        else:
            n = np.array([-v[1], v[0]])
            keys = [float(n @ m) for m in mids]
        return [lines[k][0] for _, k in sorted(zip(keys, idx))]

    first = best_vp(list(range(len(items))))
    if first is None:
        return None
    rest = [k for k in range(len(items)) if k not in first[1]]
    second = best_vp(rest)
    if second is None:
        return None
    out = []
    for v, idx in (first, second):
        idx = idx[:8]  # 每族只留最長的 8 條
        out.append(ordered(v, idx))
    return out


def subpixel_lines(img, dil, lines, iters=3):
    """每條直線用它附近的亮線像素（以亮度加權）重新擬合，得到次像素精度。

    霍夫線段的端點是整數像素，用端點擬合的線會偏 1 個像素上下；球場角在畫面外時（例：後方機位看不到
    近端底線），外推會把這 1 個像素放大好幾倍。線條邊緣半亮的像素帶著次像素的位置資訊，所以用頂帽亮度
    加權，不用二值遮罩。同一條白線常被找成兩條貼在一起的線（線的兩側邊緣各一條），先併成一組一起擬合；
    靠近別組直線的像素（交叉點、遠端貼在一起的單打與雙打邊線）不用，免得被拉偏。
    像素太少的線維持原樣。回傳跟 lines 一樣的格式、一樣的順序（同一組的線拿到同一條結果）。"""
    import cv2
    import numpy as np

    if not lines:
        return lines
    h, w = img.shape[:2]
    gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    k = max(9, (min(h, w) // 50) | 1)
    top = cv2.morphologyEx(gray, cv2.MORPH_TOPHAT, cv2.getStructuringElement(cv2.MORPH_RECT, (k, k))).astype(np.float64)
    ys, xs = np.nonzero(dil)
    wt = top[ys, xs]
    keep = wt > 0
    pts, wt = np.stack([xs[keep], ys[keep]], 1).astype(np.float64), wt[keep]
    if len(pts) == 0:
        return lines
    band = max(3.0, 0.004 * min(h, w))
    coef = [np.array(l[0], float) for l in lines]
    mids = [np.array(l[3], float) for l in lines]
    # 分組：方向差不到 2°、互相離中點不到兩倍帶寬＝同一條白線
    group = list(range(len(lines)))
    for i in range(len(lines)):
        for j in range(i):
            if group[j] != j:
                continue
            cosang = abs(coef[i][:2] @ coef[j][:2])
            if cosang > math.cos(math.radians(2.0)) and abs(coef[j][:2] @ mids[i] + coef[j][2]) < 2 * band and abs(coef[i][:2] @ mids[j] + coef[i][2]) < 2 * band:
                group[i] = j
                break
    reps = sorted(set(group))
    cur = {g: coef[g] for g in reps}
    for _ in range(iters):
        L = np.array([cur[g] for g in reps])
        dist = np.abs(pts @ L[:, :2].T + L[:, 2])
        nxt = {}
        for gi, g in enumerate(reps):
            sel = dist[:, gi] < band
            if len(reps) > 1:
                sel &= np.delete(dist, gi, axis=1).min(axis=1) > band + 2.0
            if sel.sum() < 40:
                nxt[g] = cur[g]
                continue
            q, ww = pts[sel], wt[sel]
            m = (q * ww[:, None]).sum(0) / ww.sum()
            c = ((q - m) * ww[:, None]).T @ (q - m) / ww.sum()
            d = np.linalg.eigh(c)[1][:, 1]
            n = np.array([-d[1], d[0]])
            if n @ cur[g][:2] < 0:
                n = -n
            nxt[g] = np.array([n[0], n[1], -(n @ m)])
        cur = nxt
    return [((float(cur[g][0]), float(cur[g][1]), float(cur[g][2])),) + tuple(l[1:]) for g, l in zip(group, lines)]


def refine_with_lines(hm, lines, w, h, iters=4):
    """用偵測到的直線（先用 subpixel_lines 修到次像素精度）把單應矩陣修準。

    每條球場線找畫面上最接近、方向一樣的直線，解「模型線上的點要落在那條直線上」的最小平方
    （以目前的深度加權，近似幾何距離），重複幾次。對得上的線不夠（少於 4 條或只有單一方向）就回傳 None。"""
    import numpy as np

    s = float(max(w, h))
    T = np.array([[1 / s, 0, -w / (2 * s)], [0, 1 / s, -h / (2 * s)], [0, 0, 1.0]])
    S = np.diag([1 / 7.0, 1 / 7.0, 1.0])
    Ti, Si = np.linalg.inv(T), np.linalg.inv(S)
    det_lines = [np.array(l[0], float) for l in lines]
    tol_px = max(6.0, 0.006 * min(w, h))
    hc = T @ hm @ Si
    hc /= np.linalg.norm(hc)
    used = 0
    for _ in range(iters):
        H = Ti @ hc @ S
        rows, dirs_used = [], set()
        for (x1, y1), (x2, y2) in COURT_LINES:
            ts = np.linspace(0.05, 0.95, 10)
            X = np.c_[x1 + (x2 - x1) * ts, y1 + (y2 - y1) * ts, np.ones(len(ts))]
            q = X @ H.T
            if np.any(np.abs(q[:, 2]) < 1e-12):
                continue
            px = q[:, :2] / q[:, 2:3]
            if not np.all(np.isfinite(px)):
                continue
            seg = px[-1] - px[0]
            if np.hypot(*seg) < 10:
                continue
            ang = math.degrees(math.atan2(seg[1], seg[0])) % 180.0
            best = None
            for L in det_lines:
                la = math.degrees(math.atan2(-L[0], L[1])) % 180.0  # 方向 (b, -a)
                if min(abs(la - ang), 180 - abs(la - ang)) > 3.0:
                    continue
                dist = float(np.mean(np.abs(px @ L[:2] + L[2])))
                if dist < tol_px and (best is None or dist < best[0]):
                    best = (dist, L)
            if best is None:
                continue
            L = best[1]
            ln = np.array([L[0], L[1], (L[2] + L[0] * w / 2 + L[1] * h / 2) / s])
            Xn = X @ S.T
            z = Xn @ hc[2]
            for xi, zi in zip(Xn, z):
                rows.append(np.outer(ln, xi).ravel() / max(abs(zi), 1e-9))
            dirs_used.add("x" if x1 == x2 else "y")
        used = len(rows) // 10
        if used < 4 or len(dirs_used) < 2:
            return None
        _, _, vt = np.linalg.svd(np.array(rows))
        hn = vt[-1].reshape(3, 3)
        if np.dot(hn.ravel(), hc.ravel()) < 0:
            hn = -hn
        hc = hn / np.linalg.norm(hn)
    return Ti @ hc @ S


def plausible(corners, w, h):
    """四個角（近左、近右、遠右、遠左）要是凸四邊形、面積夠大。"""
    import numpy as np

    c = np.array(corners)
    area = 0.5 * abs(np.dot(c[:, 0], np.roll(c[:, 1], 1)) - np.dot(c[:, 1], np.roll(c[:, 0], 1)))
    if area < 0.03 * w * h:
        return False
    cross = []
    for i in range(4):
        a, b, d = c[i], c[(i + 1) % 4], c[(i + 2) % 4]
        cross.append((b[0] - a[0]) * (d[1] - b[1]) - (b[1] - a[1]) * (d[0] - b[0]))
    return all(x > 0 for x in cross) or all(x < 0 for x in cross)


def detect_court(img):
    """回傳 (四角像素 [近左、近右、遠右、遠左], 分數) 或 None。

    直線依消失點分成兩族，各取兩條組成四邊形，對應到球場模型上的哪兩條線都試（底線、雙打發球線、
    前發球線；雙打或單打邊線），再用整個球場模型的白線吻合度打分。看不到的線（被擋住、被標註蓋住）
    不影響，只要其他線對得上。
    """
    import cv2
    import numpy as np

    h, w = img.shape[:2]
    mask = white_mask(img)
    dil = cv2.dilate(mask, np.ones((5, 5), np.uint8))
    lines = line_clusters(mask)
    if len(lines) < 4:
        return None
    fams = vp_families(lines, w, h)
    if fams is None:
        return None
    ys = (-HL, -LS, -SS, SS, LS, HL)
    xs = (-HW, -SW, 0.0, SW, HW)
    unit = np.float32([(0, 0), (1, 0), (1, 1), (0, 1)])
    model_to_unit = []
    for ib, yb in enumerate(ys):
        for yt in ys[ib + 1:]:
            for il, xl in enumerate(xs):
                for xr in xs[il + 1:]:
                    model = np.float32([(xl, yb), (xr, yb), (xr, yt), (xl, yt)])
                    model_to_unit.append(cv2.getPerspectiveTransform(model, unit).astype(np.float64))
    model_to_unit = np.array(model_to_unit)

    # 兩族輪流當「底線方向」；每族已依位置排序，所以 i<j、k<m 的四邊形配上 yb<yt、xl<xr 的模型，
    # 一定有一種對應是真的（或差一個對稱，鏡像之後再修正）
    cands = []
    for widths, sides in ((fams[0], fams[1]), (fams[1], fams[0])):
        for i in range(len(widths)):
            for j in range(i + 1, len(widths)):
                top, bot = widths[i], widths[j]
                for k in range(len(sides)):
                    for m in range(k + 1, len(sides)):
                        left, right = sides[k], sides[m]
                        quad = [intersect(bot, left), intersect(bot, right), intersect(top, right), intersect(top, left)]
                        if any(p is None or abs(p[0]) > 2 * w or abs(p[1]) > 2 * h for p in quad):
                            continue
                        if not plausible(quad, w, h):
                            continue
                        cands.append(cv2.getPerspectiveTransform(unit, np.float32(quad)).astype(np.float64))
    if not cands:
        return None
    hs = (np.array(cands)[:, None] @ model_to_unit[None]).reshape(-1, 3, 3)
    coarse = court_samples(6, (0.5,))
    scores = np.concatenate([court_score_many(hs[i:i + 4096], dil, coarse) for i in range(0, len(hs), 4096)])
    top_idx = np.argsort(-scores)[:24]
    fine_s = court_samples(24)
    fine_sc = court_score_many(hs[top_idx], dil, fine_s)
    b = int(np.argmax(fine_sc))
    best = (float(fine_sc[b]), hs[top_idx[b]])
    if best[1] is None or best[0] < 0.35:
        return None
    hm = best[1]
    fine = court_samples(60)
    refined = refine_with_lines(hm, subpixel_lines(img, dil, lines), w, h)
    line_fit = False
    if refined is not None and court_score(refined, dil, fine) >= court_score(hm, dil, fine) - 0.02:
        hm, line_fit = refined, True
    corners = project(hm, [(-HW, -HL), (HW, -HL), (HW, HL), (-HW, HL)])
    # 近端＝畫面下方（側面機位時前後本來就對稱，交給多機位外掛判斷）
    if (corners[0][1] + corners[1][1]) < (corners[2][1] + corners[3][1]):
        corners = corners[[2, 3, 0, 1]]
    # 球場線前後、左右都對稱，鏡像的對應也會吻合；用繞行方向排除鏡像（從地面上方看，
    # 近左 → 近右 → 遠右 → 遠左 在畫面座標裡是順時針，帶號面積為負）
    c = np.array(corners)
    signed = np.dot(c[:, 0], np.roll(c[:, 1], -1)) - np.dot(np.roll(c[:, 0], -1), c[:, 1])
    if signed > 0:
        corners = corners[[1, 0, 3, 2]]
    # 對不上足夠的直線時才退回：四個角各自小範圍搜尋
    cur = [list(map(float, c)) for c in corners]
    model4 = np.float32([(-HW, -HL), (HW, -HL), (HW, HL), (-HW, HL)])

    def sc_of(cs):
        return court_score(cv2.getPerspectiveTransform(model4, np.float32(cs)).astype(np.float64), dil, fine)

    score = sc_of(cur)
    for step in (() if line_fit else (4.0, 2.0, 1.0)):
        improved = True
        while improved:
            improved = False
            for ci in range(4):
                for dx, dy in ((step, 0), (-step, 0), (0, step), (0, -step)):
                    trial = [c[:] for c in cur]
                    trial[ci][0] += dx
                    trial[ci][1] += dy
                    s2 = sc_of(trial)
                    if s2 > score + 1e-4:
                        cur, score, improved = trial, s2, True
    if not plausible(cur, w, h):
        return None
    return cur, score


# ── 人：偵測、追蹤、骨架 ───────────────────────────


def pick_providers(device, available):
    """device：auto（有 CUDA 就用，沒有用 CPU）、cpu、cuda（沒有 CUDA 就報錯，不默默改用 CPU）。"""
    cuda = "CUDAExecutionProvider" in available
    if device == "cpu" or (device == "auto" and not cuda):
        return ["CPUExecutionProvider"]
    if device in ("auto", "cuda") and cuda:
        return ["CUDAExecutionProvider", "CPUExecutionProvider"]
    if device == "cuda":
        raise RuntimeError("要求用 GPU（--device cuda），但 onnxruntime 沒有 CUDA：請安裝 onnxruntime-gpu，或改用 --device auto／cpu")
    raise ValueError(f"不認得的運算裝置：{device}（可用 auto、cpu、cuda）")


def device_from_env():
    d = os.environ.get("BMCOACH_DEVICE", "auto").strip().lower()
    return d if d in ("auto", "cpu", "cuda") else "auto"


class Models:
    def __init__(self, paths, device="auto"):
        import onnxruntime as ort

        opts = ort.SessionOptions()
        opts.log_severity_level = 3
        # 主程式給的執行緒上限（保留核心給別的程式；見設定 reserve_cores）
        n = threads_from_env()
        if n:
            opts.intra_op_num_threads = n
            opts.inter_op_num_threads = 1
        prov = pick_providers(device, ort.get_available_providers())
        self.det = ort.InferenceSession(paths["yolox_s.onnx"], opts, providers=prov)
        self.pose = ort.InferenceSession(paths["blazepose.onnx"], opts, providers=prov)
        # 實際用到的（CUDA 載入失敗時 onnxruntime 會退回 CPU；表頭照實寫）
        self.device = "cuda" if self.det.get_providers()[0] == "CUDAExecutionProvider" else "cpu"
        self.det_in = self.det.get_inputs()[0].name
        self.pose_in = self.pose.get_inputs()[0]
        self._grids = None

    def _anchors(self):
        import numpy as np

        if self._grids is None:
            grids, strides = [], []
            for s in (8, 16, 32):
                n = 640 // s
                xv, yv = np.meshgrid(np.arange(n), np.arange(n))
                grids.append(np.stack((xv, yv), 2).reshape(-1, 2))
                strides.append(np.full((n * n, 1), s))
            self._grids = (np.concatenate(grids), np.concatenate(strides))
        return self._grids

    def persons(self, img, min_score=0.3):
        """YOLOX：回傳 [(x, y, w, h, 分數)]（只要「人」）。"""
        import cv2
        import numpy as np

        h, w = img.shape[:2]
        r = min(640 / h, 640 / w)
        rgb = cv2.cvtColor(img, cv2.COLOR_BGR2RGB)
        pad = np.full((640, 640, 3), 114.0, np.float32)
        pad[: int(h * r), : int(w * r)] = cv2.resize(rgb, (int(w * r), int(h * r))).astype(np.float32)
        out = self.det.run(None, {self.det_in: pad.transpose(2, 0, 1)[None]})[0][0]
        grids, strides = self._anchors()
        xy = (out[:, :2] + grids) * strides
        wh = np.exp(out[:, 2:4]) * strides
        score = out[:, 4] * out[:, 5]  # 物體 × 「人」類別
        keep = score > min_score
        boxes = np.c_[xy[keep] - wh[keep] / 2, wh[keep]] / r
        sc = score[keep]
        if len(sc) == 0:
            return []
        idx = cv2.dnn.NMSBoxes(boxes.tolist(), sc.tolist(), min_score, 0.5)
        idx = np.array(idx).reshape(-1)
        return [(*boxes[i].tolist(), float(sc[i])) for i in idx]

    def pose33(self, img, box):
        """BlazePose：在人框周圍切正方形，回傳 33 點 [(x, y, 信心)]；失敗回傳 None。"""
        import cv2
        import numpy as np

        x, y, bw, bh = box[:4]
        side = max(bw, bh) * 1.25
        cx, cy = x + bw / 2, y + bh / 2
        x0, y0 = int(round(cx - side / 2)), int(round(cy - side / 2))
        s = int(round(side))
        if s < 8:
            return None
        H, W = img.shape[:2]
        crop = np.zeros((s, s, 3), np.uint8)
        sx0, sy0, sx1, sy1 = max(0, x0), max(0, y0), min(W, x0 + s), min(H, y0 + s)
        if sx1 <= sx0 or sy1 <= sy0:
            return None
        crop[sy0 - y0: sy1 - y0, sx0 - x0: sx1 - x0] = img[sy0:sy1, sx0:sx1]
        inp = cv2.cvtColor(cv2.resize(crop, (256, 256), interpolation=cv2.INTER_AREA), cv2.COLOR_BGR2RGB).astype(np.float32) / 255.0
        shape = self.pose_in.shape
        blob = inp[None] if (len(shape) == 4 and shape[-1] == 3) else inp.transpose(2, 0, 1)[None]
        outs = self.pose.run(None, {self.pose_in.name: blob})
        lm = conf = None
        for o in outs:
            if o.size == 195:
                lm = o.reshape(39, 5)
            elif o.size == 1:
                conf = float(o.reshape(-1)[0])
        if lm is None or (conf is not None and conf < 0.5):
            return None
        vis = 1 / (1 + np.exp(-lm[:33, 3]))
        k = s / 256.0
        return [(x0 + float(lm[i, 0]) * k, y0 + float(lm[i, 1]) * k, float(vis[i])) for i in range(33)]


def iou(a, b):
    ax0, ay0, aw, ah = a[:4]
    bx0, by0, bw, bh = b[:4]
    ix = max(0.0, min(ax0 + aw, bx0 + bw) - max(ax0, bx0))
    iy = max(0.0, min(ay0 + ah, by0 + bh) - max(ay0, by0))
    inter = ix * iy
    u = aw * ah + bw * bh - inter
    return inter / u if u > 0 else 0.0


class Tracker:
    """依 IoU 與球場位置連續追蹤；跟丟太久就開新的編號，最後再依半場合併、重新編號。"""

    def __init__(self, to_court=None):
        self.to_court = to_court
        self.tracks = {}  # id → {"last": box, "pos": (x, y), "t": 最後出現時間}
        self.next = 1

    def court_pos(self, box):
        if self.to_court is None:
            return None
        x, y, w, h = box[:4]
        p = self.to_court((x + w / 2, y + h))
        return p

    def update(self, boxes, t):
        assigned = {}
        cands = []
        for i, b in enumerate(boxes):
            for tid, tr in self.tracks.items():
                if t - tr["t"] > 1.0:
                    continue
                o = iou(b, tr["last"])
                pb, pt = self.court_pos(b), tr["pos"]
                dist = math.hypot(pb[0] - pt[0], pb[1] - pt[1]) if pb and pt else None
                if o > 0.1 or (dist is not None and dist < 1.2 * max(0.15, t - tr["t"]) / 0.15):
                    cands.append((-(o + (1.0 / (1.0 + dist) if dist is not None else 0.0)), i, tid))
        cands.sort()
        used_b, used_t = set(), set()
        for _, i, tid in cands:
            if i in used_b or tid in used_t:
                continue
            used_b.add(i)
            used_t.add(tid)
            assigned[i] = tid
        for i, b in enumerate(boxes):
            tid = assigned.get(i)
            if tid is None:
                tid = self.next
                self.next += 1
                assigned[i] = tid
            self.tracks[tid] = {"last": b, "pos": self.court_pos(b), "t": t}
        # 超過 1.5 秒沒出現的編號不會再被配對（上面只看 1 秒內的），留著只會讓每幀越比越慢
        for tid in [k for k, tr in self.tracks.items() if t - tr["t"] > 1.5]:
            self.tracks.pop(tid)
        return assigned


class TrackStats:
    """邊跑邊記每個追蹤片段的位置與同時出現的組合，最後決定重新編號。
    不必把整支影片的骨架留在記憶體裡（兩小時的影片也一樣）。

    位置：有球場時用球場座標（公尺，y<0＝近端）；沒有時用畫面位置代替（畫面下方＝近端）。"""

    def __init__(self):
        self.s = {}  # 片段 → [出現幀數, Σx, Σy, 有位置的幀數]
        self.combos = {}  # 同一幀出現的片段組合 → 幀數

    def add(self, items):
        """items：[(片段編號, (x, y) 或 None)]，同一幀的人。"""
        key = frozenset(t for t, _ in items)
        self.combos[key] = self.combos.get(key, 0) + 1
        for tid, pos in items:
            st = self.s.setdefault(tid, [0, 0.0, 0.0, 0])
            st[0] += 1
            if pos is not None:
                st[1] += pos[0]
                st[2] += pos[1]
                st[3] += 1

    def mapping(self):
        """原始片段 → 球員編號：單打近端 1、遠端 2；雙打近端 1、2，遠端 3、4（依左右）。
        出現太少的片段（路人、誤判）不列入＝輸出時丟掉。"""
        if not self.s:
            return {}
        stats = {t: {"n": v[0], "x": v[1] / max(1, v[3]), "y": v[2] / max(1, v[3])} for t, v in self.s.items()}
        total = max(v["n"] for v in stats.values())
        main = {t: v for t, v in stats.items() if v["n"] >= 0.05 * total}
        near = sorted([t for t, v in main.items() if v["y"] < 0], key=lambda t: -main[t]["n"])
        far = sorted([t for t, v in main.items() if v["y"] >= 0], key=lambda t: -main[t]["n"])
        n_frames = sum(self.combos.values())
        crowded = sum(c for k, c in self.combos.items() if len(k & main.keys()) >= 3)
        doubles = crowded > 0.3 * n_frames
        mapping = {}
        if not doubles:
            for t in near:
                mapping[t] = 1
            for t in far:
                mapping[t] = 2
            return mapping
        for i, t in enumerate(sorted(near[:2], key=lambda t: main[t]["x"])):
            mapping[t] = 1 + i
        for i, t in enumerate(sorted(far[:2], key=lambda t: -main[t]["x"])):
            mapping[t] = 3 + i
        for t in near[2:] + far[2:]:
            # 其他片段併到同半場、平均位置最近的人
            pool = near[:2] if t in near else far[:2]
            best = min(pool, key=lambda u: abs(main[u]["x"] - main[t]["x"]))
            mapping[t] = mapping[best]
        return mapping


# ── 球（粗略） ─────────────────────────────────


class ShuttleFinder:
    def __init__(self, scale):
        self.prev = []
        self.last = None
        self.scale = scale

    def find(self, gray, person_boxes):
        import cv2
        import numpy as np

        self.prev.append(gray)
        if len(self.prev) > 3:
            self.prev.pop(0)
        if len(self.prev) < 3:
            return None
        d1 = cv2.absdiff(self.prev[2], self.prev[1])
        d2 = cv2.absdiff(self.prev[1], self.prev[0])
        motion = cv2.bitwise_and((d1 > 25).astype(np.uint8), (d2 > 15).astype(np.uint8))
        bright = (gray > 140).astype(np.uint8)
        m = cv2.bitwise_and(motion, bright)
        n, _, st, cen = cv2.connectedComponentsWithStats(m, connectivity=8)
        cands = []
        lo, hi = 2 * self.scale ** 2, 120 * self.scale ** 2
        for i in range(1, n):
            area = st[i, cv2.CC_STAT_AREA]
            if area < lo or area > hi:
                continue
            x, y = cen[i]
            if any(bx - 10 < x < bx + bw + 10 and by - 10 < y < by + bh + 10 for bx, by, bw, bh, *_ in person_boxes):
                continue
            cands.append((float(x), float(y), float(area)))
        if not cands:
            self.last = None
            return None
        if self.last:
            c = min(cands, key=lambda c: math.hypot(c[0] - self.last[0], c[1] - self.last[1]))
            if math.hypot(c[0] - self.last[0], c[1] - self.last[1]) > 200 * self.scale:
                c = max(cands, key=lambda c: c[2])
                conf = 0.3
            else:
                conf = 0.5
        else:
            c = max(cands, key=lambda c: c[2])
            conf = 0.3
        self.last = c
        return [c[0], c[1], conf]


# ── 一支影片 ─────────────────────────────────


def open_video(path):
    """打開影片並檢查基本資訊；壞掉、空的、尺寸或幀率不合理都直接說清楚。回傳 (cap, fps, 幀數, 寬, 高, 備註)。"""
    import cv2

    if not os.path.isfile(path):
        raise RuntimeError(f"找不到影片：{path}")
    if os.path.getsize(path) < 1024:
        raise RuntimeError(f"影片檔太小（{os.path.getsize(path)} bytes），可能沒錄完或損毀：{path}")
    cap = cv2.VideoCapture(path)
    if not cap.isOpened():
        raise RuntimeError(f"打不開影片（損毀或格式不支援）：{path}")
    notes = []
    fps = cap.get(cv2.CAP_PROP_FPS)
    if not (fps and math.isfinite(fps) and 1.0 <= fps <= 1000.0):
        notes.append(f"影片沒有可信的幀率（{fps}），先當 30 fps；時間以每幀的時間戳為準")
        fps = 30.0
    n = int(cap.get(cv2.CAP_PROP_FRAME_COUNT) or 0)
    w = int(cap.get(cv2.CAP_PROP_FRAME_WIDTH) or 0)
    h = int(cap.get(cv2.CAP_PROP_FRAME_HEIGHT) or 0)
    if w <= 0 or h <= 0 or w > 16384 or h > 16384:
        ok, img = cap.read()
        if not ok:
            raise RuntimeError(f"影片讀不到任何畫面（損毀或格式不支援）：{path}")
        h, w = img.shape[:2]
        cap.set(cv2.CAP_PROP_POS_FRAMES, 0)
    return cap, fps, max(n, 0), w, h, notes


def threads_from_env():
    """主程式設的 BMCOACH_THREADS（分析可用的執行緒數）；沒設或不合理回 None（交給函式庫自己決定）。"""
    try:
        n = int(os.environ.get("BMCOACH_THREADS", ""))
        return n if n >= 1 else None
    except ValueError:
        return None


def detect_stride_from_env(device="cpu"):
    """找人模型隔幾幀跑一次（環境變數 BMCOACH_DETECT_STRIDE；沒設時 CPU 每 3 幀、GPU 每幀）。"""
    default = 1 if device == "cuda" else 3
    try:
        return max(1, int(os.environ.get("BMCOACH_DETECT_STRIDE", str(default))))
    except ValueError:
        return default


def kp_anchor(kp):
    """看得到的關鍵點範圍與錨點（水平中心、最低點＝腳）；看得到的點太少回 None。"""
    pts = [(x, y) for x, y, c in kp if c >= 0.3]
    if len(pts) < 4:
        return None
    xs, ys = [p[0] for p in pts], [p[1] for p in pts]
    x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
    return ((x0 + x1) / 2.0, y1, x0, y0, x1, y1)


def pose_roi(anchor, score, w, h):
    """下一幀算骨架用的範圍：這一幀的關鍵點範圍加邊界（跟著人移動）。"""
    _, _, x0, y0, x1, y1 = anchor
    px, py = max(16.0, (x1 - x0) * 0.2), max(16.0, (y1 - y0) * 0.15)
    rx0, ry0 = max(0.0, x0 - px), max(0.0, y0 - py)
    return [rx0, ry0, min(float(w), x1 + px) - rx0, min(float(h), y1 + py) - ry0, score]


def process_video(path, cam_id, out_dir, models, rep, frac0, frac1, out_name=None, runner="plugin"):
    """一支影片 → cam<k>.perception.jsonl（單獨執行時是 out_name）。邊讀邊寫（記憶體不隨影片長度成長）；
    每幀先用追蹤器的原始片段編號，最後一行寫「片段 → 球員編號」的對照（匯入時套用）。

    runner：plugin＝主程式呼叫（表頭寫這台電腦上的完整路徑）；standalone＝單獨執行（表頭只寫檔名，
    另一台裝置上的完整路徑沒有意義，回到本機靠影片身分配對）。"""
    import cv2

    ident = video_identity(path)  # 先算：影片打不開也要知道是哪一支
    cap, fps, n, w, h, notes = open_video(path)
    # 球場：平均取樣幾幀，挑分數最高的
    court = None
    picks = [int((k + 0.5) * n / 8) for k in range(8)] if n > 0 else [k * 30 for k in range(8)]
    for k, idx in enumerate(picks):
        cap.set(cv2.CAP_PROP_POS_FRAMES, idx)
        ok, img = cap.read()
        if not ok:
            continue
        # 手動點球場角用的畫面（只有主程式用得到；單獨執行不寫，免得雲端硬碟多一堆圖）
        if runner == "plugin" and (k == 0 or not os.path.exists(os.path.join(out_dir, f"cam{cam_id + 1}_frame.jpg"))):
            cv2.imwrite(os.path.join(out_dir, f"cam{cam_id + 1}_frame.jpg"), img)
        r = detect_court(img)
        if r and (court is None or r[1] > court[1]):
            court = r
        rep.progress(frac0 + (frac1 - frac0) * 0.03 * (k + 1) / 8, f"機位 {cam_id + 1}：找球場線")
    cap.set(cv2.CAP_PROP_POS_FRAMES, 0)
    to_court = None
    if court:
        hm = homography(court[0], [(-HW, -HL), (HW, -HL), (HW, HL), (-HW, HL)])

        def to_court(p, hm=hm):
            q = project(hm, [p])[0]
            return (float(q[0]), float(q[1]))

    tracker = Tracker(to_court)
    shuttle = ShuttleFinder(max(w, h) / 1920.0)
    # 找人模型（最慢的一步）每 N 幀跑一次；中間幀用上一幀的骨架範圍繼續算骨架（骨架仍然逐幀）
    device = getattr(models, "device", "cpu")
    detect_stride = detect_stride_from_env(device)

    def on_court(b):
        # 只留站在球場（含周圍 1.5 m）裡的人：排除觀眾、裁判
        p = to_court((b[0] + b[2] / 2, b[1] + b[3]))
        return abs(p[0]) < HW + 1.5 and abs(p[1]) < HL + 2.0

    carried = []
    stats = TrackStats()
    out = os.path.join(out_dir, out_name or f"cam{cam_id + 1}.perception.jsonl")
    shown = path if runner == "plugin" else os.path.basename(path)
    video = {"path": shown, "width": w, "height": h, "fps": fps, "frames": n or None,
             "name": ident["name"], "size_bytes": ident["size_bytes"], "id": ident["id"],
             "duration_s": round(n / fps, 3) if n else None}
    producer = {"name": "bmcoach-perception", "version": PLUGIN_VERSION, "runner": runner, "device": device,
                "detector": "yolox_s", "pose": "blazepose", "detect_stride": detect_stride,
                "models": {k: v[1] for k, v in MODELS.items()}}
    i = 0
    n_shuttle = 0
    last_t = None
    fixed_t = 0
    step_us = max(1, int(round(1e6 / fps)))
    t_start = time.time()
    with open(out, "w", encoding="utf-8") as f:
        f.write(json.dumps({"type": "header", "schema": "bmcoach.perception/0.1", "camera_id": cam_id,
                            "video": video, "skeleton": "blazepose33", "has_end_record": True,
                            "producer": producer, "audio": shown},
                           ensure_ascii=False) + "\n")
        if court:
            f.write(json.dumps({"type": "court", "corners_px": [[round(x, 1), round(y, 1)] for x, y in court[0]], "conf": round(court[1], 3)}) + "\n")
        while True:
            ok, img = cap.read()
            if not ok:
                break
            # 時間用每幀的時間戳（可變幀率的手機影片也對）；缺了或倒退才用推算的
            t_ms = cap.get(cv2.CAP_PROP_POS_MSEC)
            t_us = int(round(t_ms * 1000)) if (t_ms and math.isfinite(t_ms) and t_ms > 0) else int(round(i * 1e6 / fps))
            if last_t is not None and t_us <= last_t:
                t_us = last_t + step_us
                fixed_t += 1
            last_t = t_us
            if i % detect_stride == 0 or not carried:
                boxes = models.persons(img)
                if to_court:
                    boxes = [b for b in boxes if on_court(b)]
                boxes = sorted(boxes, key=lambda b: -b[4])[:6]
                entries = [(b, b, None) for b in boxes]  # （算骨架的範圍, 人框, 人框對應的關鍵點錨點）
            else:
                entries = carried
            # 先算骨架、把延續的人框移到這一幀，再交給追蹤器與找球——不然延續幀拿到的是上一幀的框，
            # 快速橫移時追蹤距離與找球的遮罩都會落後
            items, carried = [], []
            for roi, b, anc in entries:
                kp = models.pose33(img, roi)
                a = kp_anchor(kp) if kp is not None else None
                if anc is not None:
                    if a is None:
                        continue  # 延續的人這一幀沒有骨架：不知道他移到哪，先放掉（下次找人會再撿回來）
                    # 人框維持找人模型的大小（下游用框高估身高比例，不能每隔幾幀跳一次），只跟著關鍵點平移
                    dx, dy = a[0] - anc[0], a[1] - anc[1]
                    b = [b[0] + dx, b[1] + dy, b[2], b[3], b[4]]
                    if to_court and not on_court(b):
                        continue  # 延續的這幾幀走出場外：和找人那一幀用同一個邊界
                items.append((b, kp))
                if a is not None:
                    carried.append((pose_roi(a, b[4], w, h), b, a))
            boxes = [b for b, _ in items]
            ids = tracker.update(boxes, t_us / 1e6)
            persons, seen = [], []
            for tid, (b, kp) in zip(ids, items):
                if kp is None:
                    continue  # 找人模型有框、骨架沒算出來：追蹤器照樣記著他（編號不會換），這一幀不輸出
                foot = (b[0] + b[2] / 2, b[1] + b[3])
                pos = to_court(foot) if to_court else (foot[0] / w - 0.5, 0.5 - foot[1] / h)
                seen.append((tid, pos))
                persons.append({"track": tid, "score": round(float(b[4]), 3), "bbox": [round(v, 1) for v in b[:4]],
                                "kpts": [[round(x, 1), round(y, 1), round(c, 3)] for x, y, c in kp]})
            stats.add(seen)
            gray = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
            sh = shuttle.find(gray, boxes)
            n_shuttle += 1 if sh else 0
            f.write(json.dumps({"type": "frame", "i": i, "t_us": t_us, "persons": persons, "shuttle": sh}, ensure_ascii=False) + "\n")
            i += 1
            if i % 15 == 0:
                el = time.time() - t_start
                eta = el / i * max(0, n - i) if n else 0
                rep.progress(frac0 + (frac1 - frac0) * (0.03 + 0.95 * i / max(n, i)), f"機位 {cam_id + 1}：骨架 {i}／{n} 幀（約剩 {eta / 60:.0f} 分鐘）")
        mapping = stats.mapping()
        f.write(json.dumps({"type": "tracks", "map": {str(k): v for k, v in sorted(mapping.items())}}) + "\n")
        # 最後一行：實際讀到幾幀。少了這一行＝沒寫完（中途被中斷）；比標頭少很多＝影片提早結束
        f.write(json.dumps({"type": "end", "frames": i, "expected": n or None}) + "\n")
    cap.release()
    if i == 0:
        raise RuntimeError(f"影片讀不到任何畫面（損毀或格式不支援）：{path}")
    if fixed_t:
        notes.append(f"{fixed_t} 幀的時間戳缺少或倒退，已依幀率補上")
    if n and i < 0.95 * n:
        # 讀得到第一幀不代表整支都好：檔案沒錄完、下載一半、尾端損毀時會提早讀不到
        notes.append(f"影片提早結束：標頭說有 {n} 幀，只讀到 {i} 幀（檔案可能沒錄完、下載不完整或尾端損毀），後面的部分沒有分析")
    n_people = len(set(mapping.values()))
    return out, {"frames": i, "people": n_people, "court": court is not None, "court_score": court[1] if court else 0.0,
                 "shuttle": n_shuttle, "notes": notes, "device": device, "seconds": round(time.time() - t_start, 1)}


# ── 進入點 ─────────────────────────────────


def write_result(out_dir, res):
    with open(os.path.join(out_dir, "result.json"), "w", encoding="utf-8") as f:
        json.dump(res, f, ensure_ascii=False, indent=2)


def run_job(job_path):
    with open(job_path, encoding="utf-8") as f:
        job = json.load(f)
    out_dir = job["out_dir"]
    rep = Reporter(out_dir)
    try:
        py = ensure_env(rep)
        if py:
            # 換到專用環境重跑自己
            return subprocess.call([py, "-I", "-X", "utf8", os.path.abspath(__file__), "--job", job_path])
        proj = job.get("project_dir") or ""

        def resolve(p):
            return p if os.path.isabs(p) else os.path.join(proj, p)

        src = resolve(job["inputs"]["video"]["file"])
        if src.endswith(".json"):
            with open(src, encoding="utf-8") as f:
                videos = [resolve(v) for v in json.load(f)]
        else:
            videos = [src]
        for v in videos:
            open_video(v)[0].release()  # 先檢查每支影片，壞的不必等模型下載完才知道
        paths = ensure_models(rep)
        n = threads_from_env()
        if n:
            import cv2

            cv2.setNumThreads(n)  # OpenCV 的解碼、縮放也守同一個上限
        models = Models(paths, device_from_env())
        outs, notes = [], []
        for k, v in enumerate(videos):
            o, info = process_video(v, k, out_dir, models, rep, k / len(videos), (k + 1) / len(videos))
            outs.append(o)
            notes.append(f"機位 {k + 1}：{info['frames']} 幀、{info['people']} 人；球場線{'找到（分數 %.2f）' % info['court_score'] if info['court'] else '沒找到（可以在介面上手動點四個角）'}；球 {info['shuttle']} 幀（粗略）")
            notes.extend(f"機位 {k + 1}：{x}" for x in info["notes"])
        if len(outs) == 1:
            produced = [{"kind": "perception_contract", "file": os.path.basename(outs[0]), "quality": 0.7, "coverage": 1.0, "n": 1}]
        else:
            with open(os.path.join(out_dir, "cams.json"), "w", encoding="utf-8") as f:
                json.dump(outs, f, ensure_ascii=False)
            # deps：清單裡引用的各機位資料，下游的快取連它們的內容一起比對
            produced = [{"kind": "perception_contract", "file": "cams.json", "quality": 0.7, "coverage": 1.0, "n": len(outs), "deps": outs}]
        rep.progress(1.0, "完成", force=True)
        write_result(out_dir, {"protocol": 1, "status": "ok", "produced": produced, "messages_zh": notes})
        return 0
    except Exception as e:  # 任何錯誤都寫成失敗結果，讓主程式顯示原因
        write_result(out_dir, {"protocol": 1, "status": "failed", "error_zh": f"{type(e).__name__}：{e}"})
        print(repr(e), file=sys.stderr)
        return 1


def out_names(videos):
    """每支影片的輸出檔名：<影片名（不含副檔名）>.perception.jsonl；同名的依序加 -2、-3。"""
    names, used = [], set()
    for v in videos:
        stem = os.path.splitext(os.path.basename(v))[0] or "video"
        name, k = f"{stem}.perception.jsonl", 2
        while name in used:
            name, k = f"{stem}-{k}.perception.jsonl", k + 1
        used.add(name)
        names.append(name)
    return names


def run_standalone(videos, out_dir, device="auto", skip_existing=False, models=None, rep=None):
    """單獨執行（Colab、其他電腦）：每支影片各自一份骨架。一支失敗不影響其他支；回傳每支的摘要。"""
    rep = rep or Reporter(None)
    os.makedirs(out_dir, exist_ok=True)
    names = out_names(videos)
    todo, summaries = [], []
    for v, name in zip(videos, names):
        out = os.path.join(out_dir, name)
        try:
            ident = video_identity(v)
        except OSError as e:
            summaries.append({"video": os.path.basename(v), "out": None, "ok": False, "error": f"讀不到影片：{e}"})
            continue
        if skip_existing and is_complete_output(out, ident):
            summaries.append({"video": ident["name"], "out": out, "ok": True, "skipped": True})
            continue
        todo.append((v, name))
    if todo and models is None:
        models = Models(ensure_models(rep), device)
    for k, (v, name) in enumerate(todo):
        try:
            out, info = process_video(v, k, out_dir, models, rep, k / len(todo), (k + 1) / len(todo), out_name=name, runner="standalone")
            summaries.append({"video": os.path.basename(v), "out": out, "ok": True, "skipped": False, **info})
        except Exception as e:  # 一支壞掉照樣做下一支
            summaries.append({"video": os.path.basename(v), "out": None, "ok": False, "error": f"{type(e).__name__}：{e}"})
    return summaries


def parse_standalone_args(argv):
    videos, out, device, skip = [], None, "auto", False
    k = 1
    while k < len(argv):
        a = argv[k]
        if a in ("--video", "--out", "--device") and k + 1 >= len(argv):
            raise ValueError(f"{a} 後面要接值")
        if a == "--skip-existing":
            skip = True
            k += 1
            continue
        if a == "--video":
            videos.append(argv[k + 1])
        elif a == "--out":
            out = argv[k + 1]
        elif a == "--device":
            device = argv[k + 1]
        else:
            raise ValueError(f"不認得的參數：{a}")
        k += 2
    if not videos or not out:
        raise ValueError("要給 --video 影片（可以多支）和 --out 輸出資料夾")
    if device not in ("auto", "cpu", "cuda"):
        raise ValueError(f"--device 只能是 auto、cpu、cuda：{device}")
    return videos, out, device, skip


def main(argv):
    if "--video" in argv:
        try:
            videos, out, device, skip = parse_standalone_args(argv)
        except ValueError as e:
            print(f"參數錯誤：{e}\n\n{__doc__}", file=sys.stderr)
            return 2
        if not deps_ok():
            print("缺少套件：pip install numpy opencv-python-headless onnxruntime（有 GPU 用 onnxruntime-gpu）", file=sys.stderr)
            return 2
        res = run_standalone(videos, out, device, skip)
        for r in res:
            print(json.dumps({"summary": r}, ensure_ascii=False), flush=True)
        return 0 if all(r["ok"] for r in res) else 1
    if "--warmup" in argv:
        rep = Reporter(None)
        try:
            py = ensure_env(rep)
            if py:
                return subprocess.call([py, "-I", "-X", "utf8", os.path.abspath(__file__), "--warmup"])
            ensure_models(rep)
            return 0
        except Exception as e:
            print(f"預先準備失敗：{e}", file=sys.stderr)
            return 1
    if "--selftest-court" in argv:
        import cv2

        img = cv2.imread(argv[argv.index("--selftest-court") + 1])
        r = detect_court(img)
        print(json.dumps({"corners": r[0] if r else None, "score": r[1] if r else 0}, ensure_ascii=False))
        return 0 if r else 1
    if "--job" in argv:
        return run_job(argv[argv.index("--job") + 1])
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
