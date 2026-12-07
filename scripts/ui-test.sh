#!/bin/sh
# 介面測試：打包發行版 → 用暫存資料夾啟動主程式（模擬第一次使用）→ 用瀏覽器走完整流程。
# 需要 Python 的 playwright 套件與 Chrome（或 playwright 自帶的 Chromium）。
set -eu
cd "$(dirname "$0")/.."
cargo build --profile dist --workspace
WORK="${TMPDIR:-/tmp}/bmcoach-ui-test-$$"
mkdir -p "$WORK"
cargo run --release -q -p bm-pack -- --out "$WORK/dist"
DIST=$(ls -d "$WORK"/dist/bmcoach-* | head -1)
PORT=${PORT:-18799}
BMCOACH_HOME="$WORK/home" BMCOACH_THROTTLE_KBPS=1500 "$DIST/bmcoach" ui --port "$PORT" --no-open > "$WORK/server.log" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null || true' EXIT
sleep 1
python3 -I tests/ui/ui_test.py "http://127.0.0.1:$PORT/" "$WORK/shots"
echo "截圖：$WORK/shots"
