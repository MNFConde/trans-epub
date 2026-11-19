#!/usr/bin/env bash
# WSL 全门禁（只检查不改写）：同步 → fmt --check → clippy -D warnings → 全量测试 + 通过总数。
# WSL 工具链 = CI 的 stable 口径（本机 Windows 工具链可能落后；fmt 先在 Windows `cargo fmt --all` 对齐）。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-gate.sh
set -e -o pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
source "$HOME/.cargo/env"
bash "$ROOT/scripts/wsl-sync.sh" >/dev/null
cd "$DST"
export CARGO_BUILD_JOBS=2
echo "toolchain: $(rustc --version) / $(cargo clippy --version)"
cargo fmt --all --check && echo FMT-OK
cargo clippy -j 2 --workspace --all-targets -- -D warnings 2>&1 | grep -E "^(error|warning)|-->|Finished" | tail -12
RUST_TEST_THREADS=2 cargo test -j 2 --workspace 2>&1 | grep -E "test result|panicked|FAILED" > /tmp/wsl-gate-tests.txt || true
cat /tmp/wsl-gate-tests.txt
awk '/test result/ {split($4,a,";"); s+=a[1]} END {print "TOTAL-PASSED", s}' /tmp/wsl-gate-tests.txt
if grep -q "FAILED\|panicked" /tmp/wsl-gate-tests.txt; then echo "GATE-RED"; exit 1; fi
echo "GATE-GREEN"
