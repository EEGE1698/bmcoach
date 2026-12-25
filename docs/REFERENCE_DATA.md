# 參考資料：戰術庫與職業統計

| 檔案 | 內容 | 怎麼來 |
| --- | --- | --- |
| `crates/bm-host/data/tactics.json` | 73 個戰術（男單 28、女單 28、男雙 31、女雙 32、混雙 31，有共用）、條件門檻、出處 | 人寫的，直接改這個檔 |
| `crates/bm-host/data/pro_reference.json` | 職業單打的統計：56 種打法的得分率、9 個位置各打什麼、147 種連續三拍組合；五個項目的球種比例 | `tools/refdata/build_reference.py` 產生，不要手改 |

## 怎麼看這些數字

- **得分率是一起出現，不是因果。** 算的是「出現過這種打法的回合，打的人最後得分的比例」。職業選手常常是已經有優勢才殺對角，所以殺對角的得分率高，不代表改打對角就會贏。
- 每個得分率都附 95% 範圍（Wilson）。連續三拍一次看 147 種，用 Benjamini–Hochberg（5%）挑出真的跟一半有差別的，只有 21 種。
- 連續三拍只算真的打到第三拍的回合，第一拍就得分的不在裡面，殺球類會看起來比實際差。
- 女單、男單分開算。左手持拍的選手由資料判斷後，正反手方向已經換過來。
- **條件門檻（墊步 70%、第一步 0.35 秒⋯）和自我測試的次數是這個程式訂的起點**，不是研究數字。

## 依據分三種

| 等級 | 意思 | 限制 |
| --- | --- | --- |
| 職業逐拍資料 | 在職業單打資料裡算得出次數和得分率 | 只有單打；不能拿來當雙打的依據（有測試擋著） |
| 文獻或教材 | 論文或 BWF 教練教材寫到的 | 出處連結寫在每個戰術下面 |
| 教練共識 | 常見教法，沒有找到數字 | 照實寫「沒有找到數字」 |

## 出處與授權

- **單打**：ShuttleSet（Wang 等，KDD 2023）與 ShuttleSet22（CoachAI Badminton Challenge 2023），[CoachAI-Projects](https://github.com/wywyWang/CoachAI-Projects)，MIT 授權（全文在最下面）。合併後去掉重複的場次：94 場、7,888 回合、81,937 拍。這裡只放算出來的統計，沒有放逐拍資料。
- **雙打球種比例**：Jhang 等（2026）DShuttleNet，[arXiv 2610.14016](https://arxiv.org/abs/2610.14016) 表 5。論文是 CC BY 4.0，引用表裡的數字；資料集本身是 CC BY-NC-SA 4.0（非商業），沒有下載、沒有拿來算。
- **雙打發接發**：Zhu 等（2023），[arXiv 2310.18572](https://arxiv.org/abs/2310.18572)。
- **站位與進攻目標**：BWF Coach Education Level 1 教材，經公開摘要整理。

## 重新產生

```sh
git clone --depth 1 https://github.com/wywyWang/CoachAI-Projects
pip install pandas numpy
python3 tools/refdata/build_reference.py CoachAI-Projects/ShuttleSet/set CoachAI-Projects/CoachAI-Challenge-IJCAI2023/ShuttleSet22/set
```

## 加一個戰術

在 `tactics.json` 的 `tactics` 加一筆，跑 `cargo test -p bm-host tactics`。測試會檢查：編號不重複、穩定打法與退路都有寫、條件對應到量得到的數字、依據查得到出處、動畫裡球一定打到另一邊而且兩邊輪流打。

位置代號從那個人自己看：第一個字是深度（`n` 貼網、`f` 前場、`m` 中場、`r` 後場），第二個字是 `f` 正手側、`c` 中間、`b` 反手側；前面加 `o` 是對手。例如 `orb` ＝ 對手的反手後場。

## CoachAI-Projects 授權全文

```text
MIT License

Copyright (c) 2022 Wei-Yao Wang

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
