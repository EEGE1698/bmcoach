# 外掛協定 v1

外掛是一個資料夾：`plugin.json`（說明檔）＋一個執行檔。執行檔可以用任何語言寫，只要會讀寫 JSON。主程式開啟時只讀說明檔，用到才啟動執行檔。

## plugin.json

```json
{
  "protocol": 1,
  "id": "footwork",
  "version": "0.1.0",
  "title_zh": "步法：墊步與第一步",
  "description_zh": "……",
  "kind": "analysis",
  "status": "ready",
  "stage": "initial",
  "entry": "bm-plug-footwork",
  "warmup": "none",
  "requires": [
    { "kind": "receives", "hint_zh": "需要擊球事件，並指定哪個是你" },
    { "kind": "pose2d", "min_coverage": 0.3 },
    { "kind": "court_map", "optional": true }
  ],
  "produces": ["split_steps", "first_steps"],
  "install": { "group": "footwork", "required": false, "recommended": true, "depends": ["hits", "court"] }
}
```

| 欄位 | 說明 |
|---|---|
| `kind` | `analysis`（參與排程）或 `tool`（由指令直接呼叫，例如示範資料） |
| `status` | `ready` 或 `planned`（只有說明檔，用來列出「還需要什麼」） |
| `stage` | `scan`、`initial`、`deep`、`demo`、`long_term`（報告分段用） |
| `entry` | 執行檔名稱（Windows 自動加 `.exe`）；`runtime` 是 `python` 時是 `.py` 檔名 |
| `runtime` | 省略＝原生執行檔；`python`＝用 Python 執行 `entry`（見「用 Python 寫外掛」） |
| `run_last` | `true`：等其他外掛都跑完才跑（例：範本比對要看這次所有的關鍵數字） |
| `warmup` | `none`（預設）或 `background`：主程式開啟時先用 `--warmup` 啟動一次（例：建 Python 環境、下載模型） |
| `requires[]` | `kind`、`min_quality`、`min_coverage`、`min_n`、`optional`、`any_of`（同一群組滿足一個即可）、`hint_zh`（解鎖清單的提示） |
| `produces[]` | 會產生的訊號種類；產出沒宣告的種類會被拒絕 |
| `install` | 打包工具用：安裝畫面分組、是否核心、是否預設勾選、相依外掛；Python 外掛另有 `files`（要一起打包的檔案）與 `downloads_zh`（第一次使用會下載什麼） |

編號（`id`）只能用小寫英數、`-`、`_`；版本只能用英數、`.`、`-`、`+`，不能有 `..`。安裝位置是 `plugins/<編號>@<版本>/`，外掛庫裡任何一個不合規定，整份外掛庫都不用（可能被竄改）。外掛庫網址只接受 https（本機測試的 `http://127.0.0.1` 例外），轉址也只准 https。

## 一次執行

1. 主程式建立 `<專案>/jobs/r<次數>-<id>/`，寫 `job.json`。
2. 執行 `<entry> --job <job.json 的絕對路徑>`，工作目錄是那個資料夾。
3. 外掛把產出寫在同一個資料夾，最後寫 `result.json`，結束碼 0＝成功。

### job.json

```json
{
  "protocol": 1,
  "plugin": "footwork",
  "project_dir": "/home/me/bmcoach/projects/20261123-081300-demo",
  "out_dir": "/home/me/bmcoach/projects/20261123-081300-demo/jobs/r001-footwork",
  "inputs": {
    "receives": { "kind": "receives", "file": "/…/jobs/r001-hits/receives.json", "quality": 0.9, "coverage": 1.0, "n": 16, "producer": "hits" },
    "pose2d": { "kind": "pose2d", "file": "/…/jobs/r001-import/pose2d.bmps", "quality": 0.9, "coverage": 0.87, "n": 2514, "producer": "import" }
  },
  "params": null
}
```

`inputs` 只含這次可用的輸入（必要的＋有提供的可選輸入），路徑都是絕對路徑。

### result.json

```json
{
  "protocol": 1,
  "status": "ok",
  "produced": [
    { "kind": "split_steps", "file": "split_steps.json", "quality": 0.7, "coverage": 0.75, "n": 16 }
  ],
  "findings_file": "findings.json",
  "messages_zh": ["16 次接球；墊步看得到 75%"],
  "error_zh": null,
  "metrics": { "footwork.split_rate": 0.5, "footwork.first_step_s": 0.21 }
}
```

`unverifiable`（選用）：這次缺資料、沒辦法重新判斷的發現編號（例：`["template:baseline"]`）。主程式不會把它們當成推翻，而是標成過期。

`metrics`（選用）：這次的關鍵數字。主程式合併所有外掛的數字成 `run_metrics`（給 `run_last` 的外掛當輸入），也用在長期追蹤（進步曲線）與建範本。名稱與顯示方式登記在 `crates/bm-core/src/metrics.rs`；沒登記的數字照樣存，但不會出現在介面上，也不會放進範本。

失敗時：`"status": "failed"` 並填 `error_zh`。外掛沒有寫出 `result.json` 就結束（崩潰），主程式會把 stderr 最後幾行當成原因。

### progress.json（選用）

執行中隨時覆寫：`{ "frac": 0.42, "message_zh": "姿態估計 1200/2900 幀" }`。介面會顯示進度。

### 快取（輸入沒變就沿用）

主程式把「外掛編號、版本、說明檔內容、執行檔、參數、每個輸入的內容指紋」算成一個鍵；鍵相同、而且上次的工作資料夾跟當時一模一樣（結果檔、產出檔都在、沒被改過），就直接沿用，不重跑。指紋：小檔看完整內容；大檔看頭尾與中間抽樣，再加大小與修改時間；資料夾遞迴看每個檔案；清單檔（多機位）連清單裡的檔案一起看。`bmcoach run --fresh` 全部重算。

### 舊結果過期

外掛這次沒有跑（條件不足、失敗、略過、沒安裝），它以前提出的發現不會被當成推翻，但也不算這次的結果：移出主清單，列在「過期」並寫出原因（例：「這次『步法』條件不足沒有跑：缺少擊球事件（第 1 次分析的結果）」）。外掛有跑但沒再提出的，才算撤回。

### 發現（findings.json）

`Vec<Finding>`（見 `crates/bm-core/src/finding.rs`）。重點：

- `id` 要穩定（同一件事每次分析都用同一個 id），才能追蹤等級變化與撤回。
- 等級（`decision`）由主程式重新計算，外掛填的會被覆蓋；要素（情境、量測、因果、提示、練習、達標、片段）由欄位推得，外掛不能自己宣稱。
- `evidence.claim` 是 `rate_above`（壞事太常發生：k/n 高於 p0）或 `consistent`（每次偏同一邊：一致次數與效果量）；`n_unseen` 是看不到的次數。
- 建議（`cue`、`practice`）要標錯用風險 `low`／`medium`／`high`；證據等級不夠時高風險建議會暫時不給。

## 用 Rust 寫外掛

```rust
use bm_core::plugin::{plugin_main, Job, PluginResult};

fn main() {
    plugin_main(|job: &Job| {
        let input = job.require_path("pose2d")?;
        // …分析，寫檔到 job.out("my_output.json")…
        job.progress(0.5, "一半了");
        Ok(PluginResult::ok().produce("my_kind", "my_output.json", 0.8, 1.0, 42).message("完成"))
    })
}
```

`plugin_main` 會處理 `--job`、`--warmup`、panic（轉成失敗結果）與結束碼。

## 用 Python 寫外掛

說明檔寫 `"runtime": "python"`、`"entry": "my_plugin.py"`。主程式用隔離模式執行：`python -I my_plugin.py --job <job.json>`（不讀 `PYTHONPATH`、使用者 site-packages，也不從目前資料夾載入模組）。直譯器依序找：環境變數 `BMCOACH_PYTHON` → 外掛專用環境 `<資料夾>/envs/<編號>/`（`bin/python3` 或 Windows 的 `Scripts\python.exe`）→ 系統的 `python3`／`python`。

缺套件時，外掛可以自己在 `envs/<編號>/` 建虛擬環境、裝套件，再用那個直譯器重跑自己（內建的影片轉骨架就是這樣）；下載的模型要驗 SHA-256。`--warmup` 時先做這些準備，使用者按分析時就不用等。

```python
#!/usr/bin/env python3
import json, sys, os
job_path = sys.argv[sys.argv.index("--job") + 1]
job = json.load(open(job_path, encoding="utf-8"))
out = job["out_dir"]
src = job["inputs"]["video"]["file"]
# …分析…
json.dump({"protocol": 1, "status": "ok", "produced": [], "messages_zh": ["完成"]},
          open(os.path.join(out, "result.json"), "w", encoding="utf-8"), ensure_ascii=False)
```

外掛只能寫自己的 job 資料夾（與自己的 `envs/`、`models/` 快取），不能修改使用者的原始檔，也不能刪除任何檔案。
