# 在 Colab 轉骨架

[在 Colab 打開](https://colab.research.google.com/github/EEGE1698/bmcoach/blob/main/colab/bmcoach_colab.ipynb)，按 ▶。

| 檔案 | 用途 |
|---|---|
| `bmcoach_colab.ipynb` | 一格筆記本：選影片從哪來、要不要 GPU、哪一版，然後下載並執行下面的程式 |
| `bmcoach_colab.py` | 全自動流程：看有沒有 GPU、裝套件、找影片（雲端硬碟或直接上傳）、一支一支轉、存回雲端硬碟或打包下載 |
| `test_bmcoach_colab.py` | 測試（不碰 Colab、不下載模型）：`python colab/test_bmcoach_colab.py` |

轉骨架本身用的是 `plugins/perception/perception.py`（跟電腦上的「影片轉骨架」同一支，Colab 程式下載同一版來用），輸出格式完全一樣。

帶回電腦：把 `.perception.jsonl` 和原片一起丟進 bmcoach，照影片身分自動配對。步驟見 [使用與開發說明](../docs/USAGE.md#在-colab-轉骨架選用)，規則見 [感知資料格式第 7 節](../docs/PERCEPTION_CONTRACT.md#7-在其他裝置轉好的骨架例如-colab)。

不用 Colab 也能跑同一套流程：

```sh
python colab/bmcoach_colab.py --source dir --videos 影片資料夾 --out 輸出資料夾
```
