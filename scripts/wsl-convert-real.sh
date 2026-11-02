#!/usr/bin/env bash
# 真书复转（带 diag 维测日志）：同步 → release 构建 CLI → 转换 tmp/forensics-src/<书>.pdf
# 到 tmp/pdf-test/<时间戳>/<书>.epub（+ .epub.diag.log）。真书源为 untracked 的 ASCII 名拷贝
#（中文路径经 wsl.exe 传参必乱码，教训 18）；默认三本 ostep go sa。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-convert-real.sh <时间戳目录名> [书名...]
# 验收对账：diag 行型口径见 docs/architecture/60-cli.md 职责 8、逐行解读 cairn/pdf-frontend.md「diag 工单速查」。
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
TS="${1:?用法: wsl-convert-real.sh <时间戳目录名> [书名...]}"; shift
BOOKS="${*:-ostep go sa}"
source "$HOME/.cargo/env"
bash "$ROOT/scripts/wsl-sync.sh" >/dev/null
cd "$DST"
export CARGO_BUILD_JOBS=2
cargo build --release -j 2 -p trans-epub-cli 2>&1 | grep -E "^error|Finished" | tail -3
OUT="$ROOT/tmp/pdf-test/$TS"
mkdir -p "$OUT"
export TRANS_EPUB_DIAG=1
for b in $BOOKS; do
  src="$ROOT/tmp/forensics-src/$b.pdf"
  [ -f "$src" ] || { echo "缺真书源: $src（先拷成 ASCII 名）"; exit 1; }
  echo "==> $b"
  "$DST/target/release/trans-epub" "$src" -o "$OUT/$b.epub" --title "$b" 2>&1 | tail -1
done
ls -la "$OUT"
