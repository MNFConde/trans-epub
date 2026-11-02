#!/usr/bin/env bash
# 夹具 diag 复核：同步后用 CLI 带 diag 转换一本 fixture，打印 diag 行——确认夹具**真的触发了**
# 目标判据路径（行为测试绿 ≠ 路径被触发：桥接夹具首版色带穿文字被掩膜切断，text-keep 零次
# 却空过，见 cairn/pdf-frontend.md「三缺口轮教训」）。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-diag-fixture.sh <夹具 相对 tests/fixtures 的目录，如 pdf/overlay> [grep 正则]
#   例：... wsl-diag-fixture.sh pdf/overlay "p3 (core|text-keep|text-exclude)"
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
FX="${1:?用法: wsl-diag-fixture.sh <pdf/<书>> [grep 正则]}"
PAT="${2:-.}"
source "$HOME/.cargo/env"
bash "$ROOT/scripts/wsl-sync.sh" >/dev/null
cd "$DST"
export CARGO_BUILD_JOBS=2 TRANS_EPUB_DIAG=1
PDF="$DST/crates/trans-epub-core/tests/fixtures/$FX/$(basename "$FX").pdf"
[ -f "$PDF" ] || { echo "夹具不存在: $PDF"; exit 1; }
cargo run -j 2 -q -p trans-epub-cli -- "$PDF" -o /tmp/diag-fixture.epub 2>&1 | tail -1
grep -E "$PAT" /tmp/diag-fixture.epub.diag.log || echo "(无匹配 diag 行——目标路径未触发？)"
