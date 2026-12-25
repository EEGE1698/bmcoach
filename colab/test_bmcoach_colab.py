"""Colab 程式的測試：不碰 Colab，也不下載模型。

python colab/test_bmcoach_colab.py
"""
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
PERCEPTION = os.path.join(ROOT, "plugins", "perception", "perception.py")


def load(path, name):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


C = load(os.path.join(HERE, "bmcoach_colab.py"), "bmcoach_colab")
P = load(PERCEPTION, "perception")


def write(path, data):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)
    return path


def fake_output(path, video, ended=True):
    """一份轉好的骨架（只有表頭與結尾，夠判斷是不是完整、是不是同一支影片）。"""
    ident = P.video_identity(video)
    lines = [json.dumps({"type": "header", "schema": "bmcoach.perception/0.1", "video": {"width": 640, "height": 360, "fps": 30, **ident},
                         "skeleton": "blazepose33", "has_end_record": True})]
    if ended:
        lines.append(json.dumps({"type": "end", "frames": 0}))
    write(path, ("\n".join(lines) + "\n").encode("utf-8"))


def test_video_extensions_match_the_main_program():
    src = open(os.path.join(ROOT, "crates", "bm-host", "src", "inspect.rs"), encoding="utf-8").read()
    m = re.search(r"const VIDEO_EXT: \[&str; \d+\] = \[([^\]]*)\]", src)
    assert m, "inspect.rs 裡找不到 VIDEO_EXT"
    rust = tuple(re.findall(r'"([^"]+)"', m.group(1)))
    assert rust == C.VIDEO_EXT, f"兩邊認得的影片副檔名要一樣：{rust} vs {C.VIDEO_EXT}"


def test_list_videos_skips_hidden_folders_and_other_files():
    d = tempfile.mkdtemp(prefix="bm-colab-ls-")
    for name in ["b.MP4", "a.mov", ".hidden.mp4", "notes.txt", "c.perception.jsonl"]:
        write(os.path.join(d, name), b"x")
    os.makedirs(os.path.join(d, "sub.mp4"))
    got = [os.path.basename(p) for p in C.list_videos(d)]
    assert got == ["a.mov", "b.MP4"], got
    assert C.list_videos(os.path.join(d, "沒有這個資料夾")) == []


def test_plan_skips_only_complete_outputs_of_the_same_video():
    d = tempfile.mkdtemp(prefix="bm-colab-plan-")
    va = write(os.path.join(d, "v", "a.mp4"), b"a" * 5000)
    vb = write(os.path.join(d, "v", "b.mp4"), b"b" * 5000)
    vc = write(os.path.join(d, "v", "c.mp4"), b"c" * 5000)
    out = os.path.join(d, "out")
    fake_output(os.path.join(out, "a.perception.jsonl"), va)              # 完整、同一支 → 跳過
    fake_output(os.path.join(out, "b.perception.jsonl"), vb, ended=False)  # 沒寫完 → 重做
    fake_output(os.path.join(out, "c.perception.jsonl"), va)              # 同名但是別支影片轉的 → 重做
    rows = C.plan([va, vb, vc], out, P)
    assert [(os.path.basename(v), n, s) for v, n, s in rows] == [
        ("a.mp4", "a.perception.jsonl", "skip"),
        ("b.mp4", "b.perception.jsonl", "todo"),
        ("c.mp4", "c.perception.jsonl", "todo"),
    ], rows


def test_choose_source():
    assert C.choose_source("auto", True, True) == "drive"
    assert C.choose_source("auto", True, False) == "upload", "雲端硬碟裡沒有影片：改成直接上傳"
    assert C.choose_source("auto", False, False) == "upload"
    assert C.choose_source("drive", False, False) == "drive", "指定了就照指定（之後會說明為什麼不行）"


def test_upload_advice_only_for_big_uploads():
    assert C.upload_advice(200e6) is None
    assert "雲端硬碟" in C.upload_advice(1.2e9)


def test_progress_lines_are_throttled_but_new_steps_always_show():
    th = C.Throttle(every_s=10)
    assert th.keep("[  1.0%] 機位 1：找人", 0.0)
    assert not th.keep("[  2.0%] 機位 1：找人", 1.0), "同一步驟 10 秒內不重複印"
    assert not th.keep("[  2.5%] 機位 1：骨架 30/900 幀", 1.5), "步驟看冒號前面：同一支機位的進度不算換步驟"
    assert th.keep("[ 50.0%] 球場：找球場線", 2.0), "換步驟要印"
    assert th.keep("[ 51.0%] 球場：找球場線", 13.0), "超過 10 秒要印"
    assert th.keep("模型下載完成", 13.5), "不是進度的訊息一律印"


def test_summary_lines():
    rows = [{"video": "a.mp4", "ok": True, "skipped": False, "frames": 900, "people": 2, "court": True, "device": "cuda", "seconds": 30.0, "notes": ["影片提早結束"]},
            {"video": "b.mp4", "ok": True, "skipped": True},
            {"video": "c.mp4", "ok": False, "error": "讀不到影片"}]
    text = "\n".join(C.summary_lines(rows))
    assert "✓ a.mp4：900 幀、2 人、球場有、CUDA 30 幀/秒" in text, text
    assert "影片提早結束" in text and "跳過" in text and "✗ c.mp4：讀不到影片" in text


STUB = '''
"""測試用的 perception.py 替身：判斷用真的那一支，轉骨架只寫表頭與結尾。"""
import importlib.util, json, os, sys
spec = importlib.util.spec_from_file_location("real", {real!r})
real = importlib.util.module_from_spec(spec); spec.loader.exec_module(real)
PLUGIN_VERSION, out_names, is_complete_output, video_identity, run_standalone = real.PLUGIN_VERSION, real.out_names, real.is_complete_output, real.video_identity, real.run_standalone
if __name__ == "__main__":
    a = sys.argv
    video, out = a[a.index("--video") + 1], a[a.index("--out") + 1]
    name = out_names([video])[0]
    os.makedirs(out, exist_ok=True)
    path = os.path.join(out, name)
    ident = video_identity(video)
    with open(path, "w", encoding="utf-8") as f:
        f.write(json.dumps({{"type": "header", "schema": "bmcoach.perception/0.1", "video": {{"width": 1, "height": 1, "fps": 30, **ident}}, "skeleton": "blazepose33"}}) + "\\n")
        f.write(json.dumps({{"type": "end", "frames": 3}}) + "\\n")
    print("[ 50.0%] 機位 1：找人", file=sys.stderr)
    print(json.dumps({{"summary": {{"video": os.path.basename(video), "out": path, "ok": True, "skipped": False, "frames": 3, "people": 2, "court": True, "device": "cpu", "seconds": 1.0}}}}, ensure_ascii=False))
'''


def run_main(args):
    return subprocess.run([sys.executable, "-X", "utf8", os.path.join(HERE, "bmcoach_colab.py"), *args], capture_output=True, text=True, encoding="utf-8")


def test_whole_run_in_folder_mode_then_rerun_skips_everything():
    d = tempfile.mkdtemp(prefix="bm-colab-run-")
    stub = os.path.join(d, "perception.py")
    with open(stub, "w", encoding="utf-8") as f:
        f.write(STUB.format(real=PERCEPTION))
    videos = os.path.join(d, "影片")
    write(os.path.join(videos, "近端.mp4"), b"1" * 4000)
    write(os.path.join(videos, "遠端.mp4"), b"2" * 4000)
    out = os.path.join(d, "骨架")
    args = ["--source", "dir", "--videos", videos, "--out", out, "--perception", stub, "--no-install", "--device", "cpu", "--work", os.path.join(d, "work")]
    r = run_main(args)
    assert r.returncode == 0, r.stdout + r.stderr
    got = sorted(os.listdir(out))
    assert got == ["近端.perception.jsonl", "遠端.perception.jsonl"], got
    assert "要轉 2 支" in r.stdout and "✓ 近端.mp4" in r.stdout, r.stdout
    assert P.is_complete_output(os.path.join(out, "近端.perception.jsonl"), P.video_identity(os.path.join(videos, "近端.mp4")))
    r2 = run_main(args)
    assert r2.returncode == 0 and "要轉 0 支，已經轉好 2 支" in r2.stdout, r2.stdout + r2.stderr


def test_too_old_perception_is_refused_clearly():
    d = tempfile.mkdtemp(prefix="bm-colab-old-")
    old = os.path.join(d, "perception.py")
    with open(old, "w", encoding="utf-8") as f:
        f.write('PLUGIN_VERSION = "0.1.0"\n')
    write(os.path.join(d, "v", "a.mp4"), b"x" * 100)
    r = run_main(["--source", "dir", "--videos", os.path.join(d, "v"), "--perception", old, "--no-install", "--device", "cpu", "--work", os.path.join(d, "w")])
    assert r.returncode != 0 and "太舊" in (r.stdout + r.stderr), r.stdout + r.stderr


def test_launcher_notebook_is_valid_and_asks_for_a_gpu():
    nb = json.load(open(os.path.join(HERE, "bmcoach_colab.ipynb"), encoding="utf-8"))
    assert nb["metadata"].get("accelerator") == "GPU", "打開時就要求 GPU 執行環境"
    code = "".join(next(c for c in nb["cells"] if c["cell_type"] == "code")["source"])
    compile(code, "launcher", "exec")
    assert "colab/bmcoach_colab.py" in code and "--ref" in code


if __name__ == "__main__":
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
            except Exception as e:  # noqa: BLE001
                fails += 1
                print("失敗", name, type(e).__name__, e)
    print(f"{'全部通過' if not fails else f'{fails} 個失敗'}")
    sys.exit(1 if fails else 0)
