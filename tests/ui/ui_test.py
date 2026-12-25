import sys, time, json
from playwright.sync_api import sync_playwright

"""介面測試：從第一次安裝一路走到看結果，截圖並檢查瀏覽器主控台沒有錯誤。

用法：python3 ui_test.py <介面網址> <截圖資料夾> [Chrome 路徑]
（scripts/ui-test.sh 會先打包、用暫存資料夾啟動主程式再呼叫這支）
"""
import os
URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:18737/"
OUT = sys.argv[2] if len(sys.argv) > 2 else "ui-shots"
CHROME = sys.argv[3] if len(sys.argv) > 3 else os.environ.get("CHROME", "/usr/bin/google-chrome")
os.makedirs(OUT, exist_ok=True)
errors = []

with sync_playwright() as p:
    b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox"]) if os.path.exists(CHROME) else p.chromium.launch()
    pg = b.new_page(viewport={"width": 1280, "height": 900}, device_scale_factor=1)
    pg.on("console", lambda m: errors.append(f"console.{m.type}: {m.text}") if m.type in ("error", "warning") else None)
    pg.on("pageerror", lambda e: errors.append(f"pageerror: {e}"))
    pg.goto(URL)
    pg.wait_for_selector("h1")
    print("H1:", pg.inner_text("h1"))
    pg.screenshot(path=f"{OUT}/1-setup.png", full_page=True)
    # 安裝
    pg.click("text=安裝並開始")
    pg.wait_for_selector(".dropcourt", timeout=5000)
    time.sleep(0.8)
    print("PILL:", pg.inner_text("#install-pill-text"), "hidden=", pg.is_hidden("#install-pill"))
    pg.click("#install-pill")
    time.sleep(0.3)
    pg.screenshot(path=f"{OUT}/2-home-installing.png", full_page=True)
    pg.click("h1")  # close popover
    # 示範
    pg.click("text=用示範資料試跑")
    pg.wait_for_selector(".running", timeout=8000)
    time.sleep(0.5)
    print("RUNNING:", pg.inner_text(".running h3"))
    pg.screenshot(path=f"{OUT}/3-project-waiting.png", full_page=True)
    pg.wait_for_selector(".hero", timeout=90000)
    time.sleep(1.5)
    print("HERO:", pg.inner_text(".hero h1"))
    pg.screenshot(path=f"{OUT}/4-project-result.png", full_page=False)
    pg.screenshot(path=f"{OUT}/5-project-full.png", full_page=True)
    # 展開第一條其他發現
    heads = pg.query_selector_all(".finding > button.head")
    print("OTHER FINDINGS:", len(heads))
    if heads:
        heads[0].click()
        time.sleep(0.3)
    chips = pg.query_selector_all(".finding.open .chip")
    if chips:
        chips[0].click()
        time.sleep(1.2)
    pg.screenshot(path=f"{OUT}/6-replay.png", full_page=False)
    # 把這次存成範本（收在「更多」裡的「跟誰比」）
    pg.click("summary:has-text('跟誰比')")
    pg.click("text=把這次存成範本")
    pg.fill(".modal input[type=text]", "示範選手")
    pg.click(".modal footer button.primary")
    pg.wait_for_function("document.querySelector('#toast') && document.querySelector('#toast').innerText.includes('已存成範本')", timeout=5000)
    print("TEMPLATE:", pg.inner_text("#toast"))
    # 舊結果過期：取消「哪個是你」重新分析 → 依賴身分的發現要移到「過期」
    pid = pg.evaluate("decodeURIComponent(location.hash.slice(4))")
    pg.evaluate("""async (pid) => { await fetch('/api/projects/' + encodeURIComponent(pid) + '/identity', {method: 'POST', headers: {'X-BM-Token': document.querySelector('meta[name=bm-token]').content, 'Content-Type': 'application/json'}, body: JSON.stringify({me: null})}); }""", pid)
    pg.reload()  # 頁面自己改的會自動更新；這裡是直接呼叫 API，所以重新載入讓頁面看到新的分析
    pg.wait_for_selector(".more.stale", timeout=90000)
    print("STALE:", pg.inner_text(".more.stale summary"))
    pg.screenshot(path=f"{OUT}/6b-stale.png", full_page=True)
    # 完整示範（雙機位 3D）
    pg.goto(URL + "#/")
    pg.wait_for_selector(".dropcourt")
    pg.click("text=完整示範（雙機位 3D）")
    pg.wait_for_selector(".hero", timeout=300000)
    time.sleep(1.5)
    print("FULL HERO:", pg.inner_text(".hero h1"))
    print("SHADOWS:", pg.inner_text(".tplbox .shadows") if pg.query_selector(".tplbox .shadows") else "none")
    pg.screenshot(path=f"{OUT}/6c-full-demo.png", full_page=True)
    # 戰術建議：選打哪一種 → 依這次的數字列出來 → 戰術庫每一個戰術都打得開、畫得出來
    pg.click(".tac-pick button:has-text('男雙')")
    pg.wait_for_selector(".tac-cols", timeout=90000)
    groups = [x.inner_text().split()[0] for x in pg.query_selector_all(".tac-cols h3")]
    print("TACTIC GROUPS:", groups)
    if groups != ["現在就能練穩", "差一點", "超過目前能力"]:
        errors.append(f"戰術建議分組不對：{groups}")
    pg.locator(".tac-advice").screenshot(path=f"{OUT}/6e-tactics-advice.png")
    pg.click(".tac-advice a:has-text('看全部')")
    pg.wait_for_selector(".tac-detail")
    time.sleep(2.5)
    pg.screenshot(path=f"{OUT}/6f-tactics.png", full_page=True)
    drawn = 0
    for d in ["ms", "ws", "md", "wd", "xd"]:
        pg.goto(URL + "#/tactics/" + d)
        pg.wait_for_selector(f".tac-tabs a[aria-current=page][href='#/tactics/{d}']")
        for href in pg.eval_on_selector_all(".tac-list a", "xs => xs.map(x => x.getAttribute('href'))"):
            pg.evaluate("h => { location.hash = h; }", href)
            pg.wait_for_selector(f".tac-list a[aria-current=true][href='{href}']", timeout=5000)
            text = pg.inner_text(".tac")
            if any(x in text for x in ("undefined", "null", "NaN")):
                errors.append(f"{href} 有沒填到的內容")
            # 每一拍都點一次：球場要真的有畫東西（不是一片底色）
            for b2 in pg.query_selector_all(".tac-step"):
                b2.click()
            n = pg.evaluate("() => { const c = document.querySelector('.tac-board canvas'); const p = c.getContext('2d').getImageData(0, 0, c.width, c.height).data; const s = new Set(); for (let i = 0; i < p.length; i += 4 * 97) s.add(p[i] << 16 | p[i + 1] << 8 | p[i + 2]); return s.size; }")
            if n < 4:
                errors.append(f"{href} 的球場沒有畫出來")
            drawn += 1
    print("TACTICS DRAWN:", drawn)
    with pg.expect_download(timeout=40000) as dl:
        pg.click("text=存成短片")
    clip = f"{OUT}/tactic.webm"
    dl.value.save_as(clip)
    print("TACTIC CLIP:", dl.value.suggested_filename, os.path.getsize(clip))
    if os.path.getsize(clip) < 20000:
        errors.append("戰術短片是空的")
    # 進步
    pg.goto(URL + "#/progress")
    pg.wait_for_selector(".prow", timeout=10000)
    time.sleep(0.4)
    print("PROGRESS PRACTICE:", len(pg.query_selector_all(".prow")), "WITH NUMBER:", len(pg.query_selector_all(".prow .mblock")), "OTHER:", len(pg.query_selector_all(".mrow")))
    sp = pg.query_selector(".spark")
    if sp:
        bb = sp.bounding_box()
        pg.mouse.move(bb["x"] + 10, bb["y"] + bb["height"] / 2)
        time.sleep(0.3)
    pg.screenshot(path=f"{OUT}/6d-progress.png", full_page=True)
    # 手機寬度
    pg.set_viewport_size({"width": 390, "height": 844})
    time.sleep(0.6)
    pg.screenshot(path=f"{OUT}/7-mobile.png", full_page=True)
    pg.set_viewport_size({"width": 1280, "height": 900})
    pg.goto(URL + "#/")
    pg.wait_for_selector(".dropcourt")
    time.sleep(0.6)
    pg.screenshot(path=f"{OUT}/8-home-after.png", full_page=True)
    b.close()

print("ERRORS:", json.dumps(errors, ensure_ascii=False, indent=1) if errors else "none")
sys.exit(1 if errors else 0)
