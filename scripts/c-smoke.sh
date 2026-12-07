#!/bin/sh
# 建置 C 介面並用 C 編譯器跑煙霧測試（靜態連結）。
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p bm-ffi
OUT="${TMPDIR:-/tmp}/bmcoach-c-smoke"
mkdir -p "$OUT"
cc -O2 -Wall -Wextra -I crates/bm-ffi/include crates/bm-ffi/tests/c/smoke.c target/release/libbm_ffi.a -lm -lpthread -ldl -o "$OUT/smoke"
"$OUT/smoke"
