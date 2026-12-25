"""產生 crates/bm-host/data/pro_reference.json：職業單打的統計數字（每個戰術的得分率、各種處境打什麼、連續球路）。

用法：
    git clone --depth 1 https://github.com/wywyWang/CoachAI-Projects
    python3 build_reference.py CoachAI-Projects/ShuttleSet/set CoachAI-Projects/CoachAI-Challenge-IJCAI2023/ShuttleSet22/set

只寫出統計結果；逐拍原始資料不放進這個專案。需要 pandas、numpy。
"""
import json, os, sys
import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from shuttleset import load

FRONT, REAR = 2.30, 4.70          # 前場、後場的分界（離網公尺），跟程式的球種辨識一致
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "bm-host", "data", "pro_reference.json")
# 雙打：DShuttleNet 論文（Jhang 等 2026，arXiv 2610.14016，CC BY 4.0）表 5 的球種次數；資料集本身限非商業使用，沒有拿來算。
# 欄位：場數、總拍數、殺、切、放網（含擋網）、推、平抽、挑、高遠、短發、長發
DOUBLES = {"md": (24, 15339, 2297, 534, 3836, 1550, 2950, 2171, 163, 1601, 237),
           "wd": (24, 31723, 6165, 2632, 5111, 1929, 3803, 7984, 2257, 1620, 222),
           "xd": (10, 7058, 901, 232, 2319, 626, 1141, 919, 122, 662, 136)}
DOUBLES_HALF = 0.10  # 論文沒有列每位選手的分布：範圍用程式比例類指標的容許值 ±10 個百分點
ZH = {"smash": "殺球", "clear": "高遠球", "drop": "切球", "lift": "挑球", "net": "網前球", "drive": "平抽", "push": "推撲", "serve_s": "短發", "serve_l": "長發"}


def wilson(k, n, z=1.96):
    p = k / n
    d = 1 + z * z / n
    c = (p + z * z / 2 / n) / d
    e = z * np.sqrt(p * (1 - p) / n + z * z / 4 / n / n) / d
    return round(p, 3), round(c - e, 3), round(c + e, 3)


def prepare(df):
    df = df.copy()
    # 左手持拍的選手：後場左側幾乎不繞頭、反手側在右邊（看資料判斷，再跟公開資料核對）
    lefty = ("momota", "marin", "he bing", "supanida", "zhao jun")
    df["left"] = df.name.apply(lambda n: any(x in n for x in lefty))
    opp = df.groupby(["rid", "player"]).left.first()
    other = np.where(df.player == "A", "B", "A")
    df["oleft"] = [bool(opp.get((r, o), False)) for r, o in zip(df.rid, other)]
    df["fx"] = np.where(df.left, -df.px, df.px)       # 擊球位置：> 0 在自己正手側
    df["bx"] = np.where(df.oleft, -df.lx, df.lx)      # 落點：> 0 在對手反手側（面對面，對右手來說是我的右邊）
    df["k2"] = np.where(df.type == "發短球", "serve_s", np.where(df.type == "發長球", "serve_l", df.kind))
    g = df.groupby("rid")
    for c in ("kind", "k2", "type", "py", "fx", "ly", "lx", "bx", "px"):
        for name, s in (("n1_", -1), ("n2_", -2), ("p1_", 1), ("p2_", 2)):
            df[name + c] = g[c].shift(s)
    return df


def patterns(df):
    """戰術 → 逐拍條件（以「我這一拍」為準）。"""
    S, C, front, rear = df.kind == "smash", (df.kind == "clear") & (df.py <= -REAR), df.py > -FRONT, df.py <= -REAR
    D = (df.kind == "drop") & (df.py <= -3.5)
    N = (df.kind == "net") & front & (df.ball_round > 1)
    toF, toR, rally = df.ly <= FRONT, df.ly >= REAR, df.ball_round >= 3
    netlike = df.n2_kind.isin(["net", "push"])
    bh, fh = df.bx > 0.6, df.bx < -0.6
    n2F, n2R, n2bh, n2fh = df.n2_ly <= FRONT, df.n2_ly >= REAR, df.n2_bx > 0.6, df.n2_bx < -0.6
    side = (df.px.abs() > 0.6) & (df.lx.abs() > 0.6)
    straight = np.sign(df.px) == np.sign(df.lx)
    vs = df.p1_kind == "smash"
    block = (df.type == "擋小球") & vs
    same = np.sign(df.bx) == np.sign(df.n2_bx)
    wide = (df.bx.abs() > 0.6) & (df.n2_bx.abs() > 0.6)
    rs, rl = df.p1_type == "發短球", df.p1_type == "發長球"
    sv = df.type == "發短球"
    return {
        "serve_short": ("短發球", sv), "serve_long": ("長發球", df.type == "發長球"),
        "ret_short_net": ("接短發放網", rs & df.type.isin(["放小球"])), "ret_short_cross": ("接短發勾對角", rs & (df.type == "勾球")),
        "ret_short_push": ("接短發推後場", rs & (df.type == "推球")), "ret_short_lift": ("接短發挑後場", rs & (df.kind == "lift")),
        "ret_long_smash": ("接長發殺球", rl & (df.kind == "smash")), "ret_long_clear": ("接長發拉高遠", rl & (df.kind == "clear")), "ret_long_drop": ("接長發切球", rl & (df.kind == "drop")),
        "third_smash": ("短發後第三拍殺球", sv & (df.n2_kind == "smash")), "third_net": ("短發後第三拍放網", sv & (df.n2_kind == "net")),
        "third_push": ("短發後第三拍推撲", sv & (df.n2_kind == "push")), "third_lift": ("短發後第三拍挑球", sv & (df.n2_kind == "lift")),
        "smash": ("殺球（含點扣）", S), "smash_straight": ("殺直線", S & side & straight), "smash_cross": ("殺對角", S & side & ~straight), "smash_body": ("殺追身、中路", S & (df.bx.abs() <= 1.3)),
        "smash_net": ("殺球後上網接著打", S & netlike & (df.n2_py > -3.0)), "smash_kill": ("殺球後上網撲球", S & (df.n2_type == "撲球")), "smash_smash": ("殺球後再殺一拍", S & (df.n2_kind == "smash")),
        "smash_lift": ("殺球後自己被迫挑球", S & (df.n2_kind == "lift")),
        "drop": ("後場切、吊", D), "drop_straight": ("切直線", D & side & straight), "drop_cross": ("切對角", D & side & ~straight), "drop_net": ("切球後上網放網", D & (df.n2_kind == "net") & (df.n2_py > -3.0)), "drop_smash": ("切球後下一拍殺球", D & (df.n2_kind == "smash")),
        "clear": ("後場高遠、平高", C), "clear_straight": ("高遠直線", C & side & straight), "clear_cross": ("高遠對角", C & side & ~straight), "clear_smash": ("高遠後下一拍殺球", C & (df.n2_kind == "smash")), "clear_drop": ("高遠後下一拍切球", C & (df.n2_kind == "drop")),
        "net_lift_smash": ("網前逼起、下一拍殺球", N & (df.n1_kind == "lift") & (df.n2_kind == "smash")), "net_lift_clear": ("網前逼起、下一拍卻打高遠", N & (df.n1_kind == "lift") & (df.n2_kind == "clear")), "net_lift_drop": ("網前逼起、下一拍切球", N & (df.n1_kind == "lift") & (df.n2_kind == "drop")),
        "net_cross": ("網前勾對角", (df.type == "勾球") & (df.ball_round > 2)), "net_kill": ("網前撲球", (df.type == "撲球")),
        "push_rear_bh": ("網前推後場反手", (df.kind == "push") & front & bh & toR), "push_rear_fh": ("網前推後場正手", (df.kind == "push") & front & fh & toR),
        "lift_rear_bh": ("網前挑後場反手", (df.kind == "lift") & front & bh & toR), "lift_rear_fh": ("網前挑後場正手", (df.kind == "lift") & front & fh & toR),
        "bh_rear_fh_front": ("先壓反手後場、再打正手網前", bh & toR & n2fh & n2F & rally), "fh_rear_bh_front": ("先壓正手後場、再打反手網前", fh & toR & n2bh & n2F & rally),
        "bh_rear_repeat": ("連兩拍壓反手後場", bh & toR & n2bh & n2R & rally), "fh_rear_bh_rear": ("先正手後場、再反手後場", fh & toR & n2bh & n2R & rally), "bh_rear_fh_rear": ("先反手後場、再正手後場", bh & toR & n2fh & n2R & rally),
        "front_repeat": ("連兩拍打同一個網前角", toF & n2F & same & wide & rally), "front_switch": ("連兩拍打不同的網前角", toF & n2F & ~same & wide & rally), "front_rear": ("先打網前、再推後場", toF & n2R & rally),
        "block": ("接殺擋網", block), "block_straight": ("接殺擋直線", block & straight), "block_cross": ("接殺擋對角", block & ~straight), "block_net": ("接殺擋網後自己再上網", block & netlike),
        "def_lift": ("接殺挑後場", (df.kind == "lift") & vs), "def_drive": ("接殺平抽反擊", (df.kind == "drive") & vs),
        "drive_exchange": ("中場連續平抽", (df.kind == "drive") & (df.n2_kind == "drive")), "rear_drive": ("被動時後場抽球", df.type == "後場抽平球"),
    }


def stat(df, mask, min_n=20):
    out = {}
    for w, name in ((False, "ms"), (True, "ws")):
        q = df[mask & (df.women == w) & df.won.notna()].drop_duplicates(["rid", "player"])
        if len(q) < min_n:
            continue
        rallies = df[df.women == w].rid.nunique()
        p, lo, hi = wilson(q.won.sum(), len(q))
        out[name] = {"n": int(len(q)), "per100": round(100 * len(q) / rallies, 1), "win": p, "lo": lo, "hi": hi}
    return out


def situations(df):
    """各種處境職業選手打什麼：位置（前中後 × 正手側、中間、反手側）→ 各球種的比例與得分率。"""
    q = df[(df.ball_round >= 2) & df.kind.notna() & df.won.notna()]
    dep = np.where(q.py > -FRONT, "front", np.where(q.py <= -REAR, "rear", "mid"))
    side = np.where(q.fx > 0.6, "fh", np.where(q.fx < -0.6, "bh", "c"))
    out = []
    for w, name in ((False, "ms"), (True, "ws")):
        for d in ("rear", "mid", "front"):
            for s in ("fh", "c", "bh"):
                t = q[(q.women == w) & (dep == d) & (side == s)]
                rows = []
                for k, v in t.groupby("kind").won.agg(["size", "sum"]).iterrows():
                    if v["size"] >= max(50, 0.03 * len(t)):
                        p, lo, hi = wilson(v["sum"], v["size"])
                        rows.append({"kind": k, "n": int(v["size"]), "share": round(v["size"] / len(t), 3), "win": p, "lo": lo, "hi": hi})
                rows.sort(key=lambda r: -r["share"])
                out.append({"discipline": name, "depth": d, "side": s, "n": int(len(t)), "win": round(float(t.won.mean()), 3), "choices": rows})
    return out


def combos(df, min_n=50):
    """所有「我打 → 對手回 → 我再打」的組合，出現至少 min_n 次的全部列出。
    偏離 50% 是否明顯：Benjamini–Hochberg 5%（同時看很多組，不能只看單一組的信賴區間）。"""
    out = []
    for w, name in ((False, "ms"), (True, "ws")):
        q = df[(df.women == w) & df.won.notna() & df.k2.notna() & df.n1_kind.notna() & df.n2_kind.notna()]
        rows = []
        for key, t in q.groupby(["k2", "n1_kind", "n2_kind"]):
            t = t.drop_duplicates(["rid", "player"])
            if len(t) >= min_n:
                p, lo, hi = wilson(t.won.sum(), len(t))
                z = abs(t.won.sum() - len(t) / 2) / np.sqrt(len(t) / 4)
                rows.append({"discipline": name, "seq": list(key), "n": int(len(t)), "win": p, "lo": lo, "hi": hi, "_z": z})
        from math import erfc
        ps = sorted((erfc(r["_z"] / np.sqrt(2)), i) for i, r in enumerate(rows))
        cut = max([k for k, (pv, _) in enumerate(ps, 1) if pv <= 0.05 * k / len(ps)], default=0)
        ok = {i for _, i in ps[:cut]}
        for i, r in enumerate(rows):
            r.pop("_z")
            r["clear"] = i in ok
        rows.sort(key=lambda r: -r["win"])
        out += rows
    return out


def shares(df):
    """每位選手每場的球種比例：平均與第 10–90 百分位。"""
    out = {}
    q = df[df.kind.notna()]
    for w, name in ((False, "ms"), (True, "ws")):
        rows = []
        for _, t in q[q.women == w].groupby(["mid", "player"]):
            if len(t) < 60:
                continue
            c = t.kind.value_counts(normalize=True)
            r = {f"strokes.share.{k}": c.get(k, 0.0) for k in ("smash", "clear", "drop", "net")}
            r["strokes.attack_ratio"] = sum(c.get(k, 0.0) for k in ("smash", "drop", "net", "push"))
            rl = t[(t.py <= -REAR) & (t.fx < -0.6)]
            if not t.left.iloc[0] and len(rl) >= 8:
                r["tactics.rear_left_backhand_rate"] = float((pd.to_numeric(rl.backhand, errors="coerce").fillna(0) > 0).mean())
            rows.append(r)
        t = pd.DataFrame(rows)
        out[name] = {k: {"mean": round(t[k].mean(), 3), "lo": round(t[k].quantile(0.1), 3), "hi": round(t[k].quantile(0.9), 3), "n": int(t[k].notna().sum())} for k in t.columns}
    for name, (matches, total, smash, drop, net, push, drive, lift, clear, ss, sl) in DOUBLES.items():
        assert smash + drop + net + push + drive + lift + clear + ss + sl == total
        v = {"strokes.share.smash": smash, "strokes.share.clear": clear, "strokes.share.drop": drop, "strokes.share.net": net + ss, "strokes.attack_ratio": smash + drop + net + ss + push}
        out[name] = {k: {"mean": round(x / total, 3), "lo": round(max(0.0, x / total - DOUBLES_HALF), 3), "hi": round(x / total + DOUBLES_HALF, 3), "n": matches} for k, x in v.items()}
    return out


def main():
    df = prepare(load(sys.argv[1:]))
    pats = {k: {"name_zh": zh, **stat(df, m)} for k, (zh, m) in patterns(df).items()}
    length = {}
    for w, name in ((False, "ms"), (True, "ws")):
        n = df[df.women == w].groupby("rid").ball_round.max()
        length[name] = {"matches": int(df[df.women == w].mid.nunique()), "rallies": int(len(n)), "strokes": int((df.women == w).sum()), "mean": round(n.mean(), 1), "median": float(n.median()),
                        "le4": round((n <= 4).mean(), 3), "ge15": round((n >= 15).mean(), 3)}
    data = {
        "schema": "bmcoach.pro_reference/1",
        "note_zh": "單打逐拍資料算出來的統計。得分率是「出現過這種打法的回合，打的人最後得分的比例」：代表一起出現，不代表照著打就會贏。",
        "sources": ["單打：ShuttleSet（Wang 等 2023，KDD）與 ShuttleSet22（IJCAI CoachAI Badminton Challenge 2023），CoachAI-Projects，MIT 授權",
                    "雙打球種比例：Jhang 等 2026，DShuttleNet，arXiv 2610.14016 表 5（論文 CC BY 4.0）"],
        "kinds_zh": ZH, "rallies": length, "shares": shares(df), "patterns": pats, "situations": situations(df), "combos": combos(df),
    }
    with open(OUT, "w", encoding="utf-8") as f:
        # 每個項目一行：檔案小，改版時看得出哪個數字變了
        f.write("{\n")
        for i, (k, v) in enumerate(data.items()):
            f.write(f"  {json.dumps(k)}: ")
            if k == "patterns":
                f.write("{\n" + ",\n".join(f"    {json.dumps(a)}: {json.dumps(b, ensure_ascii=False)}" for a, b in v.items()) + "\n  }")
            elif k in ("situations", "combos"):
                f.write("[\n" + ",\n".join("    " + json.dumps(x, ensure_ascii=False) for x in v) + "\n  ]")
            else:
                f.write(json.dumps(v, ensure_ascii=False))
            f.write(",\n" if i < len(data) - 1 else "\n")
        f.write("}\n")
    print("寫好", os.path.normpath(OUT), os.path.getsize(OUT), "位元組；", len(pats), "種打法、", len(data["combos"]), "種連續球路")


if __name__ == "__main__":
    main()
