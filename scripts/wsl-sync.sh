#!/usr/bin/env bash
# Windows 仓库树 → WSL 副本同步（Defender 误报时代的 WSL 副本工作流，
# 口径 cairn/wsl-environment.md 教训 15/18）。无 rsync，用 cp；排除产物/依赖目录。
# 用法（Git Bash 侧）：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-sync.sh
# 副本位置可用 TRANS_EPUB_WSL_DST 覆盖（默认 /root/trans-epub）；副本无 .git，别在里面 git 操作。
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
mkdir -p "$DST"
rm -rf "$DST/crates" "$DST/docs" "$DST/scripts" "$DST/.githooks"
cp -r "$ROOT/crates" "$ROOT/docs" "$ROOT/scripts" "$ROOT/.githooks" "$DST/"
cp -f "$ROOT/Cargo.toml" "$ROOT/Cargo.lock" "$DST/"
echo "synced -> $DST"
