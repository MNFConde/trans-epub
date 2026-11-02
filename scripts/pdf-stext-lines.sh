#!/usr/bin/env bash
# PDF 页行几何取证（WSL 侧，需 mupdf-tools）：对指定页（1 基）逐 stext 行打印
# bbox y0/y1/x0/x1 + 首字体名/字号 + 文本前 40 字——看标题上下行距、页脚是否被劈成多对象、
# 字体是否 Bold（粗体层信号）。页号口径：mutool 1 基；产物 img-NNN / diag pN 为 0 基。
# 用法：MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 env PDF=/mnt/d/<仓库>/tmp/forensics-src/go.pdf bash /mnt/d/<仓库>/scripts/pdf-stext-lines.sh 18 21
#   中文路径经 wsl.exe 传参必乱码——PDF 先拷成 ASCII 名（教训 18）。
set -e
: "${PDF:?需要 PDF=<ASCII 路径> 环境变量}"
[ $# -gt 0 ] || { echo "用法: PDF=<pdf> pdf-stext-lines.sh <1基页号...>"; exit 1; }
for p in "$@"; do
  echo "=== page $p ==="
  mutool draw -F stext "$PDF" "$p" 2>/dev/null | python3 -c '
import sys, re, html
data = sys.stdin.read()
for m in re.finditer(r"<line bbox=\"([^\"]+)\"[^>]*>(.*?)</line>", data, re.S):
    bbox = [float(v) for v in m.group(1).split()]
    body = m.group(2)
    fonts = re.findall(r"<font name=\"([^\"]+)\" size=\"([^\"]+)\"", body)
    chars = "".join(html.unescape(c) for c in re.findall(r"<char [^>]*c=\"([^\"]*)\"", body))
    f = fonts[0] if fonts else ("?", "?")
    print("y0=%6.1f y1=%6.1f x0=%5.1f x1=%5.1f %-28s %5s %s" % (bbox[1], bbox[3], bbox[0], bbox[2], f[0][-28:], f[1], chars[:40]))
'
done
