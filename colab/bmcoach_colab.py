"""bmcoach Colab：影片轉骨架（全自動）。

在 Google Colab 打開 colab/bmcoach_colab.ipynb，按 ▶ 就會：
  1. 看有沒有分到 GPU，裝好對應的 onnxruntime
  2. 找影片：雲端硬碟「我的雲端硬碟/bmcoach/影片」；那裡沒有影片就請你直接上傳（影片小時才建議）
  3. 下載跟這份程式同一版的 perception.py——就是電腦上「影片轉骨架」外掛那一支，輸出格式完全一樣
  4. 一支一支轉成 <影片名>.perception.jsonl：存回雲端硬碟「bmcoach/骨架」，或打包下載
已經轉好、而且影片沒換的會跳過；中途斷線重跑只補沒做完的。

回到電腦：把骨架和原片一起丟進 bmcoach，會照「影片身分」自動配對（規則見 docs/PERCEPTION_CONTRACT.md）。

這支程式只負責搬檔案、裝套件、叫 perception.py；轉骨架本身全部在 perception.py 裡，
跟電腦上的外掛是同一份程式碼（不另外寫一份）。

也可以在一般命令列跑（不用雲端硬碟、不跳視窗）：
  python bmcoach_colab.py --source dir --videos 影片資料夾 --out 輸出資料夾 [--perception perception.py]
"""
import argparse
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
import zipfile

REPO = "EEGE1698/bmcoach"
# 跟主程式認得的影片副檔名一樣（crates/bm-host/src/inspect.rs 的 VIDEO_EXT；測試會比對）
VIDEO_EXT = ("mp4", "mov", "m4v", "mkv", "avi", "webm", "mts", "wmv")
# 直接上傳時，影片加起來超過這個大小就建議改用雲端硬碟（瀏覽器上傳大檔慢、斷了要重傳）
UPLOAD_HINT_MB = 500
DRIVE_MOUNT = "/content/drive"
DRIVE_VIDEOS = "bmcoach/影片"
DRIVE_OUT = "bmcoach/骨架"


def say(msg=""):
    print(msg, flush=True)


# ── 純邏輯（不碰 Colab，測試直接測） ─────────────────────────


def list_videos(folder):
    """資料夾裡的影片（照檔名排；略過隱藏檔與子資料夾）。"""
    if not os.path.isdir(folder):
        return []
    out = []
    for name in sorted(os.listdir(folder)):
        path = os.path.join(folder, name)
        ext = os.path.splitext(name)[1].lower().lstrip(".")
        if not name.startswith(".") and ext in VIDEO_EXT and os.path.isfile(path):
            out.append(path)
    return out


def plan(videos, out_dir, P):
    """每支影片要做什麼：(影片, 輸出檔名, "skip"｜"todo")。P 是 perception 模組（輸出檔名、完整性、影片身分都用它的，跟外掛一致）。"""
    names = P.out_names(videos)
    rows = []
    for v, name in zip(videos, names):
        done = P.is_complete_output(os.path.join(out_dir, name), P.video_identity(v))
        rows.append((v, name, "skip" if done else "todo"))
    return rows


def choose_source(requested, drive_mounted, drive_has_videos):
    """auto：雲端硬碟掛得上而且裡面有影片就用它，不然改成直接上傳。"""
    if requested in ("drive", "upload", "dir"):
        return requested
    return "drive" if drive_mounted and drive_has_videos else "upload"


def fmt_size(n):
    return f"{n / 1e9:.2f} GB" if n >= 1e9 else f"{n / 1e6:.0f} MB"


def upload_advice(total_bytes):
    if total_bytes > UPLOAD_HINT_MB * 1e6:
        return (f"這次上傳了 {fmt_size(total_bytes)}。超過 {UPLOAD_HINT_MB} MB 的影片建議改放雲端硬碟「{DRIVE_VIDEOS}」，"
                "上傳中斷不用重來，下次也能直接重跑。")
    return None


def parse_summary(line):
    """perception.py 每支影片在標準輸出印一行 {"summary": {...}}。"""
    line = line.strip()
    if not line.startswith('{"summary"'):
        return None
    try:
        return json.loads(line)["summary"]
    except (ValueError, KeyError):
        return None


_PROGRESS = re.compile(r"^\[\s*([\d.]+)%\]\s*(.*)$")


class Throttle:
    """perception.py 的進度一秒一行；筆記本裡每 10 秒或換一個步驟才印一行，不洗版。"""

    def __init__(self, every_s=10.0):
        self.every, self.last_t, self.last_step = every_s, 0.0, None

    def keep(self, line, now):
        m = _PROGRESS.match(line.strip())
        if not m:
            return True
        step = m.group(2).split("：")[0]
        if step != self.last_step or now - self.last_t >= self.every:
            self.last_t, self.last_step = now, step
            return True
        return False


def summary_lines(rows):
    out = []
    for r in rows:
        if not r.get("ok"):
            out.append(f"✗ {r.get('video')}：{r.get('error', '失敗')}")
        elif r.get("skipped"):
            out.append(f"・{r.get('video')}：之前已經轉好，跳過")
        else:
            court = "有" if r.get("court") else "沒找到"
            speed = f"{r['frames'] / r['seconds']:.0f} 幀/秒" if r.get("seconds") else ""
            out.append(f"✓ {r.get('video')}：{r.get('frames')} 幀、{r.get('people')} 人、球場{court}、{r.get('device', '?').upper()} {speed}".rstrip())
            for n in r.get("notes") or []:
                out.append(f"    {n}")
    return out


# ── 環境與檔案（Colab 專用的部分） ───────────────────────────


def in_colab():
    try:
        import google.colab  # noqa: F401
        return True
    except ImportError:
        return False


def has_gpu():
    if not shutil.which("nvidia-smi"):
        return False
    return subprocess.run(["nvidia-smi", "-L"], capture_output=True).returncode == 0


def ort_providers():
    """在新的 Python 裡看 onnxruntime 有哪些運算方式（不在這個筆記本裡 import，免得裝了新版要重開）。"""
    r = subprocess.run([sys.executable, "-c", "import onnxruntime as o; print(','.join(o.get_available_providers()))"],
                       capture_output=True, text=True)
    return r.stdout.strip().split(",") if r.returncode == 0 else []


def missing_modules():
    code = "import importlib.util as u; print(','.join(m for m in ('numpy', 'cv2') if u.find_spec(m) is None))"
    r = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    return [m for m in r.stdout.strip().split(",") if m]


def pip(*pkgs):
    say(f"安裝：{' '.join(pkgs)}")
    subprocess.run([sys.executable, "-m", "pip", "install", "-q", "--upgrade", *pkgs], check=True)


def ensure_packages(gpu):
    names = {"numpy": "numpy", "cv2": "opencv-python-headless"}
    miss = missing_modules()
    if miss:
        pip(*(names[m] for m in miss))
    prov = ort_providers()
    if gpu and "CUDAExecutionProvider" not in prov:
        pip("onnxruntime-gpu")
        prov = ort_providers()
        if "CUDAExecutionProvider" not in prov:
            say("GPU 版的 onnxruntime 裝不起來，這次改用 CPU（會比較慢，結果一樣）。")
    elif not prov:
        pip("onnxruntime")
        prov = ort_providers()
    if not prov:
        raise RuntimeError("onnxruntime 裝不起來，沒辦法轉骨架")
    return "cuda" if "CUDAExecutionProvider" in prov else "cpu"


def resolve_commit(ref):
    """分支名稱 → 這一刻的 commit；記在輸出裡，之後查得到是哪一版轉的。查不到就照原樣用。"""
    req = urllib.request.Request(f"https://api.github.com/repos/{REPO}/commits/{ref}", headers={"Accept": "application/vnd.github.sha"})
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            sha = r.read().decode("ascii").strip()
            return sha if len(sha) == 40 else ref
    except OSError:
        return ref


def fetch_perception(ref, work):
    """下載這一版的 perception.py（跟電腦上的外掛同一支）。"""
    os.makedirs(work, exist_ok=True)
    dest = os.path.join(work, "perception.py")
    url = f"https://raw.githubusercontent.com/{REPO}/{ref}/plugins/perception/perception.py"
    urllib.request.urlretrieve(url, dest)
    if os.path.getsize(dest) < 1000:
        raise RuntimeError(f"下載的 perception.py 不對（{url}）")
    return dest


def load_module(path):
    spec = importlib.util.spec_from_file_location("bmcoach_perception", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def mount_drive():
    try:
        from google.colab import drive
        drive.mount(DRIVE_MOUNT)
        return True
    except Exception as e:  # 使用者沒同意、或不在 Colab
        say(f"沒有掛上雲端硬碟（{e}）。")
        return False


def upload_videos(dest):
    """直接上傳：檔案存到 dest。"""
    from google.colab import files
    os.makedirs(dest, exist_ok=True)
    say(f"請選影片上傳（影片加起來超過 {UPLOAD_HINT_MB} MB 建議改放雲端硬碟「{DRIVE_VIDEOS}」）。")
    here = os.getcwd()
    os.chdir(dest)  # files.upload() 存在目前的資料夾
    try:
        got = files.upload()
    finally:
        os.chdir(here)
    return [os.path.join(dest, n) for n in got]


def copy_into(src, folder):
    os.makedirs(folder, exist_ok=True)
    dst = os.path.join(folder, os.path.basename(src))
    shutil.copyfile(src, dst)
    return dst


def run_one(script, video, out_dir, device):
    """叫 perception.py 轉一支（跟電腦上的外掛同一段程式）；進度照印，回傳它的摘要。"""
    cmd = [sys.executable, "-X", "utf8", script, "--video", video, "--out", out_dir, "--device", device]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    summary = None
    th = Throttle()
    for line in proc.stdout:
        s = parse_summary(line)
        if s is not None:
            summary = s
        elif line.strip() and th.keep(line, time.time()):
            say("  " + line.rstrip())
    proc.wait()
    return summary or {"video": os.path.basename(video), "ok": False, "error": f"perception.py 結束碼 {proc.returncode}"}


# ── 主流程 ──────────────────────────────────────────────


def main(argv=None):
    ap = argparse.ArgumentParser(description="bmcoach：在 Colab 把影片轉成骨架")
    ap.add_argument("--source", choices=["auto", "drive", "upload", "dir"], default="auto")
    ap.add_argument("--device", choices=["auto", "cpu", "cuda"], default="auto")
    ap.add_argument("--ref", default="main", help="用哪一版的 perception.py（分支、標籤或 commit）")
    ap.add_argument("--videos", help="--source dir 時的影片資料夾")
    ap.add_argument("--out", help="輸出資料夾（預設：雲端硬碟 bmcoach/骨架，或上傳模式的暫存區）")
    ap.add_argument("--perception", help="用這份 perception.py，不下載（測試或離線用）")
    ap.add_argument("--no-install", action="store_true", help="不檢查、不安裝套件（自己的環境已經裝好時）")
    ap.add_argument("--work", default="/content/bmcoach_colab" if in_colab() else os.path.join(os.getcwd(), "bmcoach_colab_work"))
    a = ap.parse_args(argv)
    t0 = time.time()

    # 1. 運算環境
    gpu = has_gpu() and a.device != "cpu"
    say(f"運算：{'有分到 GPU' if gpu else '沒有 GPU，用 CPU（比較慢，結果一樣）'}")
    device_ok = ("cuda" if gpu else "cpu") if a.no_install else ensure_packages(gpu)
    if a.device == "cuda" and device_ok != "cuda":
        raise SystemExit("指定要用 GPU，可是這台沒有可用的 GPU：到「執行階段 → 變更執行階段類型」選 GPU，或改成自動")
    device = a.device if a.device != "auto" else device_ok

    # 2. perception.py：跟電腦上的外掛同一支
    if a.perception:
        script, version = a.perception, "local"
    else:
        version = resolve_commit(a.ref)
        script = fetch_perception(version, a.work)
    P = load_module(script)
    if not hasattr(P, "run_standalone"):
        raise SystemExit(f"這一版（{version}）的 perception.py 太舊，沒有單獨執行模式：版本請填 main 或更新的")
    say(f"影片轉骨架：perception.py {P.PLUGIN_VERSION}（{REPO}@{version[:12]}）")

    # 3. 影片從哪來
    drive_ok = False
    drive_videos = os.path.join(DRIVE_MOUNT, "MyDrive", DRIVE_VIDEOS)
    if a.source in ("auto", "drive") and in_colab():
        drive_ok = mount_drive()
        if drive_ok:
            os.makedirs(drive_videos, exist_ok=True)
    source = choose_source(a.source, drive_ok, bool(list_videos(drive_videos)) if drive_ok else False)
    if source == "drive":
        if not drive_ok:
            raise SystemExit("雲端硬碟沒有掛上：重跑時在跳出的視窗按允許，或改用直接上傳")
        videos = list_videos(drive_videos)
        out_dir = a.out or os.path.join(DRIVE_MOUNT, "MyDrive", DRIVE_OUT)
        if not videos:
            raise SystemExit(f"雲端硬碟「{DRIVE_VIDEOS}」裡還沒有影片：放進去之後再按一次 ▶")
    elif source == "upload":
        if not in_colab():
            raise SystemExit("直接上傳只能在 Colab 用；命令列請用 --source dir --videos 資料夾")
        if drive_ok:
            say(f"雲端硬碟「{DRIVE_VIDEOS}」裡沒有影片，改成直接上傳。")
        videos = sorted(upload_videos(os.path.join(a.work, "影片")))
        out_dir = a.out or os.path.join(a.work, "骨架")
        hint = upload_advice(sum(os.path.getsize(v) for v in videos))
        if hint:
            say(hint)
    else:
        if not a.videos:
            raise SystemExit("--source dir 要給 --videos 影片資料夾")
        videos = list_videos(a.videos)
        out_dir = a.out or os.path.join(a.work, "骨架")
    if not videos:
        raise SystemExit("沒有找到影片（認得的副檔名：" + "、".join(VIDEO_EXT) + "）")
    os.makedirs(out_dir, exist_ok=True)

    # 4. 一支一支轉：先在 Colab 自己的磁碟上做，做完才放到輸出資料夾（雲端硬碟上不會留半個檔）
    rows = plan(videos, out_dir, P)
    say(f"影片 {len(rows)} 支：要轉 {sum(1 for r in rows if r[2] == 'todo')} 支，已經轉好 {sum(1 for r in rows if r[2] == 'skip')} 支")
    results = []
    local_out = os.path.join(a.work, "進行中")
    os.makedirs(local_out, exist_ok=True)
    for k, (v, name, status) in enumerate(rows):
        if status == "skip":
            results.append({"video": os.path.basename(v), "ok": True, "skipped": True, "out": os.path.join(out_dir, name)})
            continue
        say(f"\n[{k + 1}/{len(rows)}] {os.path.basename(v)}（{fmt_size(os.path.getsize(v))}）")
        src = copy_into(v, os.path.join(a.work, "影片")) if source == "drive" else v
        r = run_one(script, src, local_out, device)
        if r.get("ok") and r.get("out"):
            final = os.path.join(out_dir, name)
            shutil.copyfile(r["out"], final)
            r["out"] = final
        results.append(r)

    # 5. 結果（哪一版、CPU 或 GPU、模型雜湊都寫在每份骨架的表頭裡，這裡不另外留檔）
    say("\n" + "\n".join(summary_lines(results)))
    done = [r for r in results if r.get("ok") and r.get("out")]
    if source == "upload" and done:
        zpath = os.path.join(a.work, "bmcoach-骨架.zip")
        with zipfile.ZipFile(zpath, "w", zipfile.ZIP_DEFLATED) as z:
            for r in done:
                z.write(r["out"], os.path.basename(r["out"]))
        say(f"\n打包好了：{os.path.basename(zpath)}（{fmt_size(os.path.getsize(zpath))}），開始下載。")
        from google.colab import files
        files.download(zpath)
    where = f"雲端硬碟「{DRIVE_OUT}」" if source == "drive" else ("下載的 zip（先解壓）" if source == "upload" else out_dir)
    say(f"\n完成（{time.time() - t0:.0f} 秒）。下一步：在電腦上打開 bmcoach，把 {where} 裡的 .perception.jsonl 和原片一起丟進去。")
    failed = [r for r in results if not r.get("ok")]
    if failed:
        say(f"有 {len(failed)} 支沒轉成功，看上面的訊息；修好後再按一次 ▶，轉好的會跳過。")
    return 1 if failed else 0


if __name__ == "__main__":
    code = main()
    if not in_colab():
        sys.exit(code)
