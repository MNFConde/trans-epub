#!/usr/bin/env bash
# mutator 全量重跑（crates 域）+ 聚合。约 1.5 小时，用受管后台任务跑（教训 16）。
# 口径（cairn/pdf-frontend.md「mutator 口径」）：必须 `-s crates`（全树会卷进 scripts/*.mjs 无测试位点）；
# 聚合按各 edn 的 `:killed N` 数字摘要求和（按 `:killed` 关键字逐条计数会把模块 edn 与 impl edn 重复算成 2 倍）。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-mutator.sh [--no-run]
#   --no-run：只聚合上次结果
set -e
ROOT=$(cd "$(dirname "$0")/.." && pwd)
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
source "$HOME/.cargo/env"
cd "$DST"
if [ "${1:-}" != "--no-run" ]; then
  bash "$ROOT/scripts/wsl-sync.sh" >/dev/null
  export CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=2
  rm -rf .metrics/mutate
  mutator --mutate-all -s crates 2>&1 | tail -5
fi
cd "$DST/.metrics/mutate"
python3 - <<'PY'
import re, glob
k = s = u = n = 0
per = []
for f in sorted(glob.glob('**/*.edn', recursive=True)):
    if not f.startswith('trans_epub_'):
        continue
    t = open(f, encoding='utf-8', errors='replace').read()
    kk = sum(int(m.group(1)) for m in re.finditer(r':killed (\d+)', t))
    ss = sum(int(m.group(1)) for m in re.finditer(r':survived (\d+)', t))
    uu = sum(int(m.group(1)) for m in re.finditer(r':uncovered (\d+)', t))
    nn = sum(int(m.group(1)) for m in re.finditer(r':sites (\d+)', t))
    k += kk; s += ss; u += uu; n += nn
    if ss:
        per.append((ss, f, nn, kk, uu))
print(f'crates 域: sites={n} killed={k} survived={s} uncovered={u} score={k / max(1, n) * 100:.1f}%')
print('--- 幸存最多的模块 ---')
for ss, f, nn, kk, uu in sorted(per, reverse=True)[:12]:
    print(f'  {ss:4d}  {f}  (sites={nn} killed={kk} uncovered={uu})')
PY
