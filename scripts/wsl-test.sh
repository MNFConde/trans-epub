#!/usr/bin/env bash
# WSL 定向测试：同步后跑 trans-epub-core 的指定测试（单测 + 集成二进制）。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-test.sh [cargo test 参数]
#   例：... wsl-test.sh --lib -- noise::tests          # 只跑 noise 单测
#       ... wsl-test.sh -- behavior::pdf               # 只跑 pdf 行为测试
#       ... wsl-test.sh -p trans-epub-cli -- diag      # 其他 crate 自带 -p 覆盖默认
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
source "$HOME/.cargo/env"
bash "$ROOT/scripts/wsl-sync.sh" >/dev/null
cd "$DST"
export CARGO_BUILD_JOBS=2
PKG=(-p trans-epub-core)
case " $* " in *" -p "*) PKG=() ;; esac
RUST_TEST_THREADS=2 cargo test -j 2 "${PKG[@]}" "$@" 2>&1 | grep -vE "^\s+Compiling|^\s+Running|^$" | tail -60
