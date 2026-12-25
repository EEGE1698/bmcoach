"""把 ShuttleSet／ShuttleSet22（MIT 授權，單打逐拍標註）讀成統一的逐拍表。

座標換成球場公尺（原點在網中央，x 向右、y 向遠端），再轉成「擊球者在近端」：
x > 0 是擊球者自己的右邊，y < 0 是擊球者半場，落點 y > 0 是對手半場。
"""
import ast, glob, os, re
import numpy as np
import pandas as pd

WOMEN = ["an se young", "an seyoung", "ratchanok", "blichfeldt", "busanan", "marin", "supanida", "chochuwong", "yigit", "sindhu", "pusarla",
         "kosetskaya", "michelle li", "yamaguchi", "chen yu fei", "chen yufei", "he bing", "kashyap", "tunjung", "wang zhi yi", "wang zhiyi"]
# 資料集的球種 → 程式的七類（發短球落在前場、發長球往上又深，照程式的分法各歸網前、挑球）
KIND = {"殺球": "smash", "點扣": "smash", "長球": "clear", "切球": "drop", "過渡切球": "drop", "挑球": "lift", "防守回挑": "lift",
        "放小球": "net", "擋小球": "net", "勾球": "net", "平球": "drive", "小平球": "drive", "後場抽平球": "drive", "防守回抽": "drive",
        "推球": "push", "撲球": "push", "發短球": "net", "發長球": "lift"}


def norm(s):
    s = re.sub(r"[^a-z]+", " ", str(s).lower()).strip()
    return {"an seyoung": "an se young", "chen yufei": "chen yu fei", "wang zhiyi": "wang zhi yi"}.get(s, s)


def load(roots):
    rows, seen = [], set()
    for root in roots:
        m = pd.read_csv(os.path.join(root, "match.csv"))
        hg = pd.read_csv(os.path.join(root, "homography.csv")).set_index("id")
        for _, r in m.iterrows():
            key = (frozenset((norm(r.winner), norm(r.loser))), int(r.year), int(r.month), int(r.day))
            if key in seen:
                continue
            seen.add(key)
            d = os.path.join(root, str(r.video).strip())
            if not os.path.isdir(d):
                c = [x for x in glob.glob(os.path.join(root, "*")) if norm(os.path.basename(x)) == norm(r.video)]
                if not c:
                    print("找不到", r.video); continue
                d = c[0]
            H = np.array(ast.literal_eval(hg.loc[r.id].homography_matrix))
            for f in sorted(glob.glob(os.path.join(d, "set*.csv"))):
                s = pd.read_csv(f)
                s["match"], s["game"], s["src"] = f"{r.tournament} {r.year} {r['round']}", int(re.search(r"set(\d)", f).group(1)), os.path.basename(os.path.dirname(root))
                s["mid"] = f"{r.year}-{r.month}-{r.day}-{norm(r.winner)}-{norm(r.loser)}"
                s["name"] = np.where(s.player == "A", norm(r.winner), norm(r.loser))
                s["H"] = [H] * len(s)
                rows.append(s)
    df = pd.concat(rows, ignore_index=True)

    def proj(px, py):
        out = np.full((len(df), 2), np.nan)
        x, y = pd.to_numeric(df[px], errors="coerce").values, pd.to_numeric(df[py], errors="coerce").values
        for H_id, idx in df.groupby("mid").indices.items():
            H = df["H"].iloc[idx[0]]
            p = H @ np.vstack([x[idx], y[idx], np.ones(len(idx))])
            # 資料集的球場圖：外框（雙打線）是 x 27.4–327.6、y 150–810
            out[idx, 0] = (p[0] / p[2] - 177.5) / 300.2 * 6.1
            out[idx, 1] = -(p[1] / p[2] - 480.0) / 660.0 * 13.4
        return out
    for k, a, b in (("p", "player_location_x", "player_location_y"), ("o", "opponent_location_x", "opponent_location_y"), ("l", "landing_x", "landing_y"), ("h", "hit_x", "hit_y")):
        q = proj(a, b)
        df[k + "x"], df[k + "y"] = q[:, 0], q[:, 1]
    df = df.drop(columns=["H"])
    # 擊球者翻到近端
    sgn = np.where(df.py > 0, -1.0, 1.0)
    for k in "polh":
        df[k + "x"] *= sgn
        df[k + "y"] *= sgn
    df["women"] = df.name.apply(lambda n: any(w in n for w in WOMEN))
    df["kind"] = df.type.map(KIND)
    df["rid"] = df.mid + "-" + df.game.astype(str) + "-" + df.rally.astype(str)
    df["ball_round"] = pd.to_numeric(df.ball_round, errors="coerce")
    df = df.sort_values(["rid", "ball_round"], kind="stable").reset_index(drop=True)
    df = df[~df.duplicated(["rid", "ball_round"], keep="last")].reset_index(drop=True)  # 一個回合標了兩次發球
    win = df.groupby("rid").getpoint_player.agg(lambda s: s.dropna().iloc[-1] if s.notna().any() else None)
    df["winner"] = df.rid.map(win)
    df["won"] = np.where(df.winner.isna(), np.nan, (df.winner == df.player).astype(float))
    return df
