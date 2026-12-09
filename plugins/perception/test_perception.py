"""perception.py 的測試（不需要模型檔）：球場偵測、追蹤與重新編號、整支影片流程（用假的模型）。

python3 -m pytest plugins/perception/test_perception.py  或  python3 plugins/perception/test_perception.py
"""
import importlib.util
import json
import math
import os
import shutil
import subprocess
import sys
import tempfile

import cv2
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("perception", os.path.join(HERE, "perception.py"))
P = importlib.util.module_from_spec(spec)
spec.loader.exec_module(P)


def camera(eye, target, f, w, h):
    eye, target = np.array(eye, float), np.array(target, float)
    z = target - eye
    z /= np.linalg.norm(z)
    x = np.cross(z, [0, 0, 1.0])
    x /= np.linalg.norm(x)
    y = np.cross(z, x)
    R = np.stack([x, y, z])
    t = -R @ eye
    K = np.array([[f, 0, w / 2], [0, f, h / 2], [0, 0, 1.0]])
    return K, R, t


def proj(K, R, t, p):
    q = K @ (R @ np.array(p, float) + t)
    return q[:2] / q[2]


def render_court(K, R, t, w, h, players=()):
    img = np.zeros((h, w, 3), np.uint8)
    img[:] = (40, 70, 160)  # 場外紅褐色
    corners = [proj(K, R, t, (x, y, 0)) for x, y in ((-3.6, -7.5), (3.6, -7.5), (3.6, 7.5), (-3.6, 7.5))]
    cv2.fillPoly(img, [np.int32(corners)], (90, 150, 40))  # 綠色場地
    for (x1, y1), (x2, y2) in P.COURT_LINES:
        a, b = proj(K, R, t, (x1, y1, 0)), proj(K, R, t, (x2, y2, 0))
        cv2.line(img, tuple(np.int32(a)), tuple(np.int32(b)), (245, 245, 245), 3, cv2.LINE_AA)
    for (x, y) in players:
        foot, head = proj(K, R, t, (x, y, 0)), proj(K, R, t, (x, y, 1.75))
        cv2.line(img, tuple(np.int32(foot)), tuple(np.int32(head)), (30, 30, 200), 12)
    return img


def corners_true(K, R, t):
    return [proj(K, R, t, (x, y, 0)) for x, y in ((-3.05, -6.70), (3.05, -6.70), (3.05, 6.70), (-3.05, 6.70))]


def max_err_any_order(found, truth):
    # 球場前後對稱：允許 180° 對調
    f = np.array(found)
    t = np.array(truth)
    e1 = np.max(np.linalg.norm(f - t, axis=1))
    e2 = np.max(np.linalg.norm(f - t[[2, 3, 0, 1]], axis=1))
    return min(e1, e2)


def test_court_rear_view():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1200, 1280, 720)
    img = render_court(K, R, t, 1280, 720, players=[(0.5, -3.5), (-0.4, 3.6)])
    r = P.detect_court(img)
    assert r is not None, "後方機位應該找得到球場"
    err = max_err_any_order(r[0], corners_true(K, R, t))
    assert err < 6.0, f"角點誤差 {err:.1f} px"
    # 近端在畫面下方、近左在左
    c = r[0]
    assert c[0][1] > c[3][1] and c[0][0] < c[1][0]


def test_court_side_view():
    K, R, t = camera((12.0, 0.0, 4.0), (0, 0, 0.8), 1000, 1280, 720)
    img = render_court(K, R, t, 1280, 720)
    r = P.detect_court(img)
    assert r is not None, "側面機位應該找得到球場"
    err = max_err_any_order(r[0], corners_true(K, R, t))
    assert err < 8.0, f"角點誤差 {err:.1f} px"


def test_court_corner_view_1080p():
    # 斜角高機位：兩族線都收斂到有限遠的消失點；1080p 檢查跟解析度有關的參數
    K, R, t = camera((-9.0, -11.0, 6.0), (0, 0, 0), 1500, 1920, 1080)
    img = render_court(K, R, t, 1920, 1080, players=[(1.0, -4.0), (-1.0, 4.2)])
    r = P.detect_court(img)
    assert r is not None, "斜角機位應該找得到球場"
    err = max_err_any_order(r[0], corners_true(K, R, t))
    assert err < 8.0, f"角點誤差 {err:.1f} px"


def test_court_labels_never_mirrored():
    # 球場線左右對稱，鏡像的對應分數一樣高；回傳的四角繞行方向必須跟真的一樣（不能左右顛倒）
    for eye, f in (((0, -12.5, 5.0), 1200), ((12.0, 0.0, 4.0), 1000), ((-9.0, -11.0, 6.0), 1100), ((3.0, 13.0, 5.5), 1100)):
        K, R, t = camera(eye, (0, 0, 0.5), f, 1280, 720)
        r = P.detect_court(render_court(K, R, t, 1280, 720))
        assert r is not None, f"{eye} 找不到球場"
        c = np.array(r[0])
        tr = np.array(corners_true(K, R, t))

        def signed(q):
            return float(np.dot(q[:, 0], np.roll(q[:, 1], -1)) - np.dot(np.roll(q[:, 0], -1), q[:, 1]))

        assert signed(c) * signed(tr) > 0, f"{eye} 四角左右顛倒"
        assert max_err_any_order(c, tr) < 8.0, f"{eye} 角點誤差太大"


def test_no_court_in_random_image():
    rng = np.random.default_rng(1)
    img = (rng.random((360, 640, 3)) * 255).astype(np.uint8)
    assert P.detect_court(img) is None


def test_relabel_singles_by_side():
    # 近端的人中途跟丟又出現（兩個片段），都要併成 1 號；遠端 2 號；偶爾出現的路人不列
    st = P.TrackStats()
    for i in range(100):
        tid_near = 5 if i < 50 else 9
        items = [(tid_near, (0.3, -3.5)), (7, (-0.2, 3.6))]
        if i == 3:
            items.append((99, (4.5, 0.0)))
        st.add(items)
    m = st.mapping()
    assert m == {5: 1, 9: 1, 7: 2}, m


def test_relabel_without_court_uses_image_position():
    # 沒找到球場時，位置是畫面座標換算的（下方＝近端，y<0）
    st = P.TrackStats()
    for _ in range(30):
        st.add([(3, (0.1, -0.3)), (4, (-0.05, 0.2))])
    assert st.mapping() == {3: 1, 4: 2}


def test_relabel_doubles_four_players():
    st = P.TrackStats()
    pos = {11: (-1.0, -3.0), 12: (1.0, -3.2), 13: (-1.1, 3.0), 14: (1.2, 3.1)}
    for _ in range(60):
        st.add(list(pos.items()))
    m = st.mapping()
    assert sorted(m.values()) == [1, 2, 3, 4], "雙打要編成 1–4"
    assert m[11] == 1 and m[12] == 2, "近端依左右：1 左、2 右"


def test_track_stats_memory_is_bounded():
    # 長影片：統計只跟片段數、組合數有關，跟幀數無關
    st = P.TrackStats()
    for i in range(200000):
        st.add([(1, (0.0, -3.0)), (2, (0.0, 3.0))])
    assert len(st.combos) == 1 and len(st.s) == 2


def test_tracker_keeps_identity():
    tr = P.Tracker(None)
    a, b = (100, 100, 50, 120, 0.9), (600, 300, 60, 140, 0.9)
    ids0 = tr.update([a, b], 0.0)
    a2, b2 = (104, 102, 50, 120, 0.9), (596, 298, 60, 140, 0.9)
    ids1 = tr.update([b2, a2], 0.033)
    assert ids1[1] == ids0[0] and ids1[0] == ids0[1]


class FakeModels:
    """不用模型：人框與關鍵點由畫面上畫的人算出來（測整條輸出流程）。"""

    def __init__(self, K, R, t, players):
        self.K, self.R, self.t, self.players = K, R, t, players

    def persons(self, img):
        out = []
        for (x, y) in self.players:
            foot, head = proj(self.K, self.R, self.t, (x, y, 0)), proj(self.K, self.R, self.t, (x, y, 1.75))
            hgt = foot[1] - head[1]
            out.append((foot[0] - hgt * 0.25, head[1], hgt * 0.5, hgt, 0.9))
        return out

    def pose33(self, img, box):
        x, y, w, h = box[:4]
        kp = [(x + w / 2, y + h * (i / 33.0), 0.9) for i in range(33)]
        return kp


def test_process_video_end_to_end():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    players = [(0.4, -3.5), (-0.3, 3.4)]
    d = tempfile.mkdtemp(prefix="bm-perc-")
    path = os.path.join(d, "clip.avi")
    vw = cv2.VideoWriter(path, cv2.VideoWriter_fourcc(*"MJPG"), 30, (960, 540))
    for i in range(45):
        vw.write(render_court(K, R, t, 960, 540, players=players))
    vw.release()
    rep = P.Reporter(None)
    out, info = P.process_video(path, 0, d, FakeModels(K, R, t, players), rep, 0.0, 1.0)
    assert info["court"], "影片裡的球場要找得到"
    assert info["frames"] >= 40
    recs = [json.loads(l) for l in open(out, encoding="utf-8")]
    assert recs[0]["type"] == "header" and recs[0]["skeleton"] == "blazepose33"
    assert any(r["type"] == "court" for r in recs)
    frames = [r for r in recs if r["type"] == "frame"]
    assert recs[-2]["type"] == "tracks", "倒數第二行是片段 → 球員編號的對照"
    assert recs[-1]["type"] == "end" and recs[-1]["frames"] == info["frames"], "最後一行是結尾（少了它就是沒寫完）"
    m = {int(k): v for k, v in recs[-2]["map"].items()}
    assert sorted(set(m.values())) == [1, 2], f"單打要編成 1（近端）、2（遠端）：{m}"
    p10 = {m[p["track"]]: p for p in frames[10]["persons"]}
    assert p10[1]["bbox"][1] > p10[2]["bbox"][1], "1 號應該在畫面下方（近端）"
    ts = [f["t_us"] for f in frames]
    assert all(b > a for a, b in zip(ts, ts[1:])), "時間戳要遞增"
    assert os.path.exists(os.path.join(d, "cam1_frame.jpg"))
    h = recs[0]
    assert h["video"]["path"] == path and h["audio"] == path, "主程式呼叫時表頭寫這台電腦上的完整路徑"
    assert h["video"]["id"] == P.video_identity(path)["id"] and h["video"]["size_bytes"] == os.path.getsize(path)
    assert h["producer"]["runner"] == "plugin" and h["producer"]["version"] == P.PLUGIN_VERSION


class CountingModels(FakeModels):
    """記錄找人模型與骨架模型各被叫了幾次。"""

    def __init__(self, *a):
        super().__init__(*a)
        self.n_persons = 0
        self.n_pose = 0

    def persons(self, img):
        self.n_persons += 1
        return super().persons(img)

    def pose33(self, img, box):
        self.n_pose += 1
        return super().pose33(img, box)


def test_person_detection_every_third_frame_but_skeleton_every_frame():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    players = [(0.4, -3.5), (-0.3, 3.4)]
    d = tempfile.mkdtemp(prefix="bm-perc-stride-")
    path = os.path.join(d, "clip.avi")
    vw = cv2.VideoWriter(path, cv2.VideoWriter_fourcc(*"MJPG"), 30, (960, 540))
    for i in range(45):
        vw.write(render_court(K, R, t, 960, 540, players=players))
    vw.release()
    m = CountingModels(K, R, t, players)
    old = os.environ.pop("BMCOACH_DETECT_STRIDE", None)
    try:
        out, info = P.process_video(path, 0, d, m, P.Reporter(None), 0.0, 1.0)
    finally:
        if old is not None:
            os.environ["BMCOACH_DETECT_STRIDE"] = old
    assert info["frames"] == 45
    assert m.n_persons == 15, f"找人模型每 3 幀一次：叫了 {m.n_persons} 次"
    assert m.n_pose == 90, f"骨架每幀每人都要算：叫了 {m.n_pose} 次"
    recs = [json.loads(l) for l in open(out, encoding="utf-8")]
    frames = [r for r in recs if r["type"] == "frame"]
    assert all(len(f["persons"]) == 2 for f in frames), "延續的幀也要有兩個人"
    # 輸出的人框高度要一致（下游用框高估身高比例；不能每 3 幀跳一次）
    for k in (0, 1):
        hs = [f["persons"][k]["bbox"][3] for f in frames]
        assert max(hs) - min(hs) < 0.5, f"人框高度跳動：{min(hs):.1f}–{max(hs):.1f}"
    m = {int(k): v for k, v in next(r for r in recs if r["type"] == "tracks")["map"].items()}
    assert sorted(set(m.values())) == [1, 2]


def test_tracker_forgets_old_ids():
    """以前舊編號從不清掉：每幀都要比對全部歷史編號，長片越跑越慢。"""
    tr = P.Tracker(None)
    for i in range(3000):
        t = i / 30.0
        # 每幀一個新面孔，位置都不重疊：每次都開新編號（模擬路人、誤判）
        tr.update([(i * 200.0, 100, 40, 100, 0.9)], t)
    assert len(tr.tracks) < 100, f"追蹤器留了 {len(tr.tracks)} 個編號"


def _clip(d, name, fps=30, n=45, vfr=False):
    """合成一段影片；vfr=True 時用 ffmpeg 改成忽快忽慢的時間戳（手機可變幀率）。"""
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    players = [(0.4, -3.5), (-0.3, 3.4)]
    raw = os.path.join(d, name + ".avi")
    vw = cv2.VideoWriter(raw, cv2.VideoWriter_fourcc(*"MJPG"), fps, (960, 540))
    for i in range(n):
        vw.write(render_court(K, R, t, 960, 540, players=players))
    vw.release()
    if not vfr:
        return raw, (K, R, t, players)
    out = os.path.join(d, name + ".mkv")
    # 每 3 幀裡有 1 幀間隔拉長成 2 倍：PTS = N/fps + floor(N/3)/fps
    r = subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", raw, "-vf", f"setpts=(N+floor(N/3))/({fps}*TB)", "-fps_mode", "vfr",
                        "-c:v", "mjpeg", "-q:v", "3", out], capture_output=True)
    if r.returncode != 0:
        return None, None
    return out, (K, R, t, players)


def test_vfr_video_keeps_real_timestamps():
    if shutil.which("ffmpeg") is None:
        print("（略過：沒有 ffmpeg）")
        return
    d = tempfile.mkdtemp(prefix="bm-perc-vfr-")
    path, cam = _clip(d, "vfr", vfr=True)
    assert path, "ffmpeg 做不出可變幀率影片"
    out, info = P.process_video(path, 0, d, FakeModels(*cam), P.Reporter(None), 0.0, 1.0)
    ts = [r["t_us"] for r in map(json.loads, open(out, encoding="utf-8")) if r["type"] == "frame"]
    dts = [b - a for a, b in zip(ts, ts[1:])]
    assert len(ts) >= 40
    longs = sum(1 for x in dts if x > 50_000)
    shorts = sum(1 for x in dts if 25_000 < x < 42_000)
    assert longs >= 10 and shorts >= 20, f"時間戳要照影片實際的間隔（長 {longs}、短 {shorts}）：{dts[:12]}"


def test_contract_accepted_by_rust_import():
    # 跨語言契約：Python 感知外掛的輸出，Rust 匯入外掛要吃得下（片段對照、33 點骨架、聲音路徑）
    exe = os.path.join(HERE, "..", "..", "target", "debug", "bm-plug-import" + (".exe" if os.name == "nt" else ""))
    if not os.path.exists(exe):
        print("（略過：匯入外掛還沒編譯）")
        return
    d = tempfile.mkdtemp(prefix="bm-perc-contract-")
    path, cam = _clip(d, "clip")
    out, info = P.process_video(path, 0, d, FakeModels(*cam), P.Reporter(None), 0.0, 1.0)
    job_dir = os.path.join(d, "job")
    os.makedirs(os.path.join(job_dir, "out"))
    job = {"protocol": 1, "plugin": "import", "project_dir": d, "out_dir": os.path.join(job_dir, "out"),
           "inputs": {"perception_contract": {"kind": "perception_contract", "file": out, "quality": 1.0, "coverage": 1.0, "n": 1, "producer": "perception"}},
           "params": None}
    jp = os.path.join(job_dir, "job.json")
    with open(jp, "w", encoding="utf-8") as f:
        json.dump(job, f)
    r = subprocess.run([exe, "--job", jp], capture_output=True, timeout=120)
    res = json.load(open(os.path.join(job_dir, "out", "result.json"), encoding="utf-8"))
    assert res["status"] == "ok", (res, r.stderr.decode("utf-8", "replace"))
    kinds = {p["kind"] for p in res["produced"]}
    assert {"pose2d", "court_corners"} <= kinds, kinds
    msg = "｜".join(res.get("messages_zh", []))
    assert "球員 2 人" in msg, msg


def test_rust_import_has_no_warning_on_a_complete_output():
    # 完整轉完的骨架（最後一行是 {"type":"end",...}）交給 Rust 匯入外掛：不能被說成「疑似不完整」、不能有「不認得的類型」
    exe = os.path.join(HERE, "..", "..", "target", "debug", "bm-plug-import" + (".exe" if os.name == "nt" else ""))
    if not os.path.exists(exe):
        print("（略過：匯入外掛還沒編譯）")
        return
    d = tempfile.mkdtemp(prefix="bm-perc-end-")
    path, cam = _clip(d, "clip")
    out, info = P.process_video(path, 0, d, FakeModels(*cam), P.Reporter(None), 0.0, 1.0)
    recs = [json.loads(l) for l in open(out, encoding="utf-8")]
    assert recs[0]["has_end_record"] is True and recs[-1]["type"] == "end"
    job_dir = os.path.join(d, "job")
    os.makedirs(os.path.join(job_dir, "out"))
    job = {"protocol": 1, "plugin": "import", "project_dir": d, "out_dir": os.path.join(job_dir, "out"),
           "inputs": {"perception_contract": {"kind": "perception_contract", "file": out, "quality": 1.0, "coverage": 1.0, "n": 1, "producer": "perception"}},
           "params": None}
    jp = os.path.join(job_dir, "job.json")
    with open(jp, "w", encoding="utf-8") as f:
        json.dump(job, f)
    r = subprocess.run([exe, "--job", jp], capture_output=True, timeout=120)
    res = json.load(open(os.path.join(job_dir, "out", "result.json"), encoding="utf-8"))
    assert res["status"] == "ok", (res, r.stderr.decode("utf-8", "replace"))
    msg = "｜".join(res.get("messages_zh", []))
    assert "不完整" not in msg and "不認得" not in msg, msg


def test_video_identity_matches_rust():
    # 跟 crates/bm-core/src/contract.rs 的 video_id_tests 用同一組資料、同一個答案：兩邊算法一模一樣
    d = tempfile.mkdtemp(prefix="bm-perc-id-")
    for size, want in [(1000, "ht1:a63f975fb0e056fdd63f4a992ddc25672b9a3feb84ad41ed1cf9bec559ac19ea"),
                       (3 * (1 << 20) + 123, "ht1:d03e57c2ec3552ad2ba985e5b284cd1f32bd08a6f6a5b43acefdf3ff7811685f")]:
        p = os.path.join(d, f"v{size}.bin")
        with open(p, "wb") as f:
            f.write(bytes((i * 7 + 3) % 251 for i in range(size)))
        got = P.video_identity(p)
        assert got["id"] == want, (size, got)
        assert got["size_bytes"] == size and got["name"] == f"v{size}.bin"


def test_standalone_run_writes_identity_and_only_file_names():
    # 單獨執行（Colab）：另一台裝置的完整路徑沒有意義，表頭只寫檔名；靠影片身分配回原片
    d = tempfile.mkdtemp(prefix="bm-perc-alone-")
    path, cam = _clip(d, "近端")
    out = os.path.join(d, "out")
    res = P.run_standalone([path], out, "cpu", models=FakeModels(*cam))
    assert res[0]["ok"] and not res[0]["skipped"], res
    assert os.path.basename(res[0]["out"]) == "近端.perception.jsonl"
    h = json.loads(open(res[0]["out"], encoding="utf-8").readline())
    assert h["video"]["path"] == "近端.avi" and h["audio"] == "近端.avi", h
    assert h["video"]["id"] == P.video_identity(path)["id"] and h["video"]["duration_s"] > 0
    assert h["producer"]["runner"] == "standalone" and h["producer"]["device"] == "cpu" and "yolox_s.onnx" in h["producer"]["models"]
    assert not [f for f in os.listdir(out) if f.endswith(".jpg")], "單獨執行不寫手動點球場用的畫面"
    # 再跑一次：轉好的跳過；寫到一半的（沒有結尾）重做
    again = P.run_standalone([path], out, "cpu", skip_existing=True, models=FakeModels(*cam))
    assert again[0]["skipped"], again
    lines = open(res[0]["out"], encoding="utf-8").read().splitlines()
    with open(res[0]["out"], "w", encoding="utf-8") as f:
        f.write("\n".join(lines[:-1]) + "\n")
    redo = P.run_standalone([path], out, "cpu", skip_existing=True, models=FakeModels(*cam))
    assert not redo[0]["skipped"] and P.is_complete_output(res[0]["out"])


def test_standalone_names_and_arguments():
    assert P.out_names(["a/x.mp4", "b/x.mov", "c/y.mp4"]) == ["x.perception.jsonl", "x-2.perception.jsonl", "y.perception.jsonl"]
    assert P.parse_standalone_args(["p", "--video", "a.mp4", "--video", "b.mp4", "--out", "o", "--skip-existing"]) == (["a.mp4", "b.mp4"], "o", "auto", True)
    for bad in (["p", "--video", "a.mp4"], ["p", "--out", "o"], ["p", "--video", "a.mp4", "--out", "o", "--device", "tpu"], ["p", "--video"]):
        try:
            P.parse_standalone_args(bad)
            raise AssertionError(f"應該拒絕：{bad}")
        except ValueError:
            pass


def test_device_choice():
    cpu, both = ["CPUExecutionProvider"], ["CUDAExecutionProvider", "CPUExecutionProvider"]
    assert P.pick_providers("auto", cpu) == cpu, "沒有 GPU：自動用 CPU"
    assert P.pick_providers("auto", both) == both
    assert P.pick_providers("cpu", both) == cpu
    try:
        P.pick_providers("cuda", cpu)
        raise AssertionError("指定 GPU 卻沒有：要說清楚，不默默改用 CPU")
    except RuntimeError as e:
        assert "onnxruntime-gpu" in str(e)
    os.environ.pop("BMCOACH_DETECT_STRIDE", None)
    assert P.detect_stride_from_env("cuda") == 1 and P.detect_stride_from_env("cpu") == 3


def test_plugin_json_version_matches_the_code():
    manifest = json.load(open(os.path.join(HERE, "plugin.json"), encoding="utf-8"))
    assert manifest["version"] == P.PLUGIN_VERSION, "表頭寫的版本要跟外掛說明檔一致"


def test_corrupt_and_empty_video_give_clear_errors():
    d = tempfile.mkdtemp(prefix="bm-perc-bad-")
    bad = os.path.join(d, "broken.mp4")
    with open(bad, "wb") as f:
        f.write(b"\x00\x00\x00\x18ftypmp42" + os.urandom(4096))
    tiny = os.path.join(d, "tiny.mp4")
    with open(tiny, "wb") as f:
        f.write(b"abc")
    for path, words in ((bad, "打不開"), (tiny, "太小"), (os.path.join(d, "missing.mp4"), "找不到")):
        try:
            P.open_video(path)
        except RuntimeError as e:
            assert words in str(e), f"{path}：{e}"
        else:
            raise AssertionError(f"{path} 應該要報錯")



class _Mover(FakeModels):
    """人照 xs[第幾幀] 移動。幀數靠每幀最後一定會叫一次的找球來數（延續幀不會叫找人模型）。"""

    def __init__(self, K, R, t, xs, y, fail_pose_at=()):
        super().__init__(K, R, t, [(xs[0], y)])
        self.xs, self.y, self.fi, self.fail = xs, y, 0, set(fail_pose_at)

    def _here(self):
        self.players = [(self.xs[min(self.fi, len(self.xs) - 1)], self.y)]

    def persons(self, img):
        self._here()
        return super().persons(img)

    def pose33(self, img, box):
        if self.fi in self.fail:
            return None
        self._here()
        return super().pose33(img, super().persons(img)[0])  # 骨架在這一幀真正的位置，不管給的範圍


def _run_mover(m, n):
    d = tempfile.mkdtemp(prefix="bm-perc-move-")
    path = os.path.join(d, "move.avi")
    vw = cv2.VideoWriter(path, cv2.VideoWriter_fourcc(*"MJPG"), 30, (960, 540))
    for i in range(n):
        vw.write(render_court(m.K, m.R, m.t, 960, 540, players=[(m.xs[min(i, len(m.xs) - 1)], m.y)]))
    vw.release()
    trk, mask = [], []
    upd, find = P.Tracker.update, P.ShuttleFinder.find

    def spy_update(self, boxes, t_s):
        trk.append([list(b) for b in boxes])
        return upd(self, boxes, t_s)

    def spy_find(self, gray, boxes):
        mask.append([list(b) for b in boxes])
        m.fi += 1
        return find(self, gray, boxes)

    P.Tracker.update, P.ShuttleFinder.find = spy_update, spy_find
    old = os.environ.get("BMCOACH_DETECT_STRIDE")
    os.environ["BMCOACH_DETECT_STRIDE"] = "3"
    try:
        out, info = P.process_video(path, 0, d, m, P.Reporter(None), 0.0, 1.0)
    finally:
        P.Tracker.update, P.ShuttleFinder.find = upd, find
        if old is None:
            os.environ.pop("BMCOACH_DETECT_STRIDE", None)
        else:
            os.environ["BMCOACH_DETECT_STRIDE"] = old
    frames = [r for r in map(json.loads, open(out, encoding="utf-8")) if r["type"] == "frame"]
    return frames, trk, mask


def test_carried_frames_move_boxes_before_tracker_and_shuttle_mask():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    xs = [-1.5 + 0.35 * i for i in range(7)]
    frames, trk, mask = _run_mover(_Mover(K, R, t, xs, -3.5), 7)
    assert len(trk) == 7 and all(len(b) == 1 for b in trk), trk
    x_trk, x_mask = [b[0][0] for b in trk], [b[0][0] for b in mask]
    # 延續幀（1、2、4、5）也要是這一幀的位置：每一幀都往右，不會停在找人的那一幀
    assert all(b > a + 5 for a, b in zip(x_trk, x_trk[1:])), f"追蹤器拿到上一幀的框：{x_trk}"
    assert all(b > a + 5 for a, b in zip(x_mask, x_mask[1:])), f"找球的遮罩用上一幀的框：{x_mask}"
    assert [f["persons"][0]["bbox"][0] for f in frames] == [round(x, 1) for x in x_trk], "輸出的框就是交給追蹤器的框"


def test_player_walking_off_court_between_detections_is_dropped_right_away():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    xs = [4.0, 4.25, 4.9, 5.1, 5.3, 5.5]  # 場邊界 HW + 1.5 = 4.55 m：第 2 幀（延續幀）就出界
    frames, _, _ = _run_mover(_Mover(K, R, t, xs, 3.4), 6)
    assert frames[0]["persons"] and frames[1]["persons"], frames[:2]
    assert frames[2]["persons"] == [], "延續幀出界也要拿掉，不等下一次找人"
    assert all(f["persons"] == [] for f in frames[3:])


def test_failed_skeleton_on_detection_frame_still_reaches_tracker():
    K, R, t = camera((0, -12.5, 5.0), (0, 0, 0), 1100, 960, 540)
    xs = [0.1 * i for i in range(6)]
    frames, trk, mask = _run_mover(_Mover(K, R, t, xs, -3.5, fail_pose_at={3}), 6)
    assert frames[3]["persons"] == []
    assert len(trk[3]) == 1, "骨架沒算出來，找人模型的框仍要交給追蹤器（編號才不會換）"
    assert len(mask[3]) == 1, "找球仍要避開這個人"
    assert frames[4]["persons"][0]["track"] == frames[2]["persons"][0]["track"]


def test_video_that_ends_early_is_reported_and_marked():
    d = tempfile.mkdtemp(prefix="bm-perc-cut-")
    path, cam = _clip(d, "clip")
    data = open(path, "rb").read()
    cut = os.path.join(d, "cut" + os.path.splitext(path)[1])
    with open(cut, "wb") as f:
        f.write(data[: len(data) * 4 // 10])  # 尾端不見（沒錄完、下載一半）
    out, info = P.process_video(cut, 0, d, FakeModels(*cam), P.Reporter(None), 0.0, 1.0)
    assert any("影片提早結束" in x for x in info["notes"]), info["notes"]
    recs = [json.loads(l) for l in open(out, encoding="utf-8")]
    assert recs[0]["has_end_record"] is True and recs[0]["video"]["frames"] == 45
    assert recs[-1] == {"type": "end", "frames": info["frames"], "expected": 45}, recs[-1]

if __name__ == "__main__":
    # Windows 主控台預設 cp1252，印中文會當掉（GitHub Actions 的 Windows 就是這樣）
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="backslashreplace")
        except (AttributeError, ValueError):
            pass
    fails = 0
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            try:
                fn()
                print("通過", name)
            except Exception as e:
                fails += 1
                print("失敗", name, repr(e))
    sys.exit(1 if fails else 0)
