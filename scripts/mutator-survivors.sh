#!/usr/bin/env bash
# mutator 幸存者按函数聚类（定性用）：列出指定 edn 里的幸存变异 = 函数 + 变异形态（old→new）。
# 定性口径：阈值比较界（<→<=）/因子算术（*→/）/diag 专用位是边界精度类，非回归；真正的覆盖空档
# 是"某条分支没有任何用例"（如顶带系列）。单个可疑位点以手工注入为准（临时 sed 注入 → 跑对应
# 单测应红 → 还原），mutator 逐位点判定两向有噪声。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/mutator-survivors.sh [edn 相对 trans_epub_core 的路径...]
#   默认 pdf 域：frontends/pdf/{noise,structure,extract,graphics}.edn + structure/HeadLevels.edn
set -e
DST="${TRANS_EPUB_WSL_DST:-/root/trans-epub}"
cd "$DST/.metrics/mutate/trans_epub_core" 2>/dev/null || { echo "无 mutator 结果，先跑 scripts/wsl-mutator.sh"; exit 1; }
FILES=("$@")
[ ${#FILES[@]} -eq 0 ] && FILES=(frontends/pdf/noise.edn frontends/pdf/structure.edn frontends/pdf/structure/HeadLevels.edn frontends/pdf/extract.edn frontends/pdf/graphics.edn)
python3 - "${FILES[@]}" <<'PY'
import re, sys, collections
for fn in sys.argv[1:]:
    try:
        t = open(fn, encoding='utf-8', errors='replace').read()
    except FileNotFoundError:
        print(f'== {fn}: 不存在'); continue
    c = collections.Counter()
    for m in re.finditer(r'\\"defn-?/?([^\\"]*)\\",(\d+),(\d+),\\"([^\\"]*)\\",\\"([^\\"]*)\\"\]" :survived', t):
        c[(m.group(1), f'{m.group(4)}→{m.group(5)}')] += 1
    print(f'== {fn} survived={sum(c.values())}')
    byf = collections.defaultdict(list)
    for (func, mut), n in sorted(c.items()):
        byf[func].append(f'{mut}×{n}' if n > 1 else mut)
    for func, muts in sorted(byf.items()):
        print(f'  {func}: ' + ', '.join(muts))
PY
