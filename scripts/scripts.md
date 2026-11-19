# scripts/ 台账

每个持久化脚本的用途与用法一行；临时探针在下方台账登记（三次法则见 [AGENTS.md](AGENTS.md)）。

## 持久化脚本

| 脚本 | 用途 | 用法 |
|---|---|---|
| [gen-epub-fixtures.py](gen-epub-fixtures.py) | 再生成 epub 前端 fixture epub 语料（fixtures/epub/ 18 本：golden 样书/ep2 ncx-only/DRM/字体混淆/zip 毒例组 slip·dup·toomany·bomb·truncated·no-container·no-opf·no-spine·missing-chapter·all-missing·missing-asset·linear + multi 负例；固定 date_time/create_system，产物一次性入库钉字节，跨 zlib 版本再生可能漂移需 diff 人工审） | `uv run --no-project python scripts/gen-epub-fixtures.py`（一次性/再生成，非门禁；纯标准库无第三方依赖；bomb 300MiB 零压缩） |
| [epubcheck.sh](epubcheck.sh) | 下载/复用 epubcheck 5.2.1，校验全部 golden epub——当前七本（产物验收·档一） | `bash scripts/epubcheck.sh`（依赖 java；`EPUBCHECK_JAR` 可指定本地 jar） |
| [mutool-smoke.sh](mutool-smoke.sh) | MuPDF 引擎渲染冒烟门（产物验收·引擎档）：对 golden 5 本渲染前 N 页并断言每页非空白，只验可渲染性不验视觉保真 | `bash scripts/mutool-smoke.sh`（依赖 mutool，Debian/Ubuntu/WSL: `apt install mupdf-tools`；未装时 SKIP 退 0；`MUTOOL_SMOKE_PAGES`/`MUTOOL_SMOKE_BLANK_RATIO` 可调） |
| [cdp-driver.mjs](cdp-driver.mjs) | 最小 CDP 客户端（http 拿 targets + 手写 WebSocket 帧），驱动带 `--remote-debugging-port` 的 Electron 阅读器做真机抽验 | `import { httpGetJson, connect } from "./cdp-driver.mjs"`（2026-10-26 自 tmp 探针按三次法则固化） |
| [koodo-scan.mjs](koodo-scan.mjs) | Koodo Reader 真机抽验扫描：重启 Koodo → 命令行开书 → 翻页收集章节标题/文本/pre 计数 + 截图 | `node scripts/koodo-scan.mjs <epub绝对路径> <截图前缀> [翻页次数]`（EXE 常量按本机 Koodo 安装位置调整；截图落 tmp/koodo/） |
| [gen-font-subset.py](gen-font-subset.py) | 再生成内置字体预子集资产（Maple Mono CN v7.9 → 8105 字 + 编程文档字符，改名 TransEpub Mono；OFL-1.1 义务） | `uv run --with fonttools python scripts/gen-font-subset.py --input <MapleMono-CN-Regular.ttf> --hanzi <8105字表.txt> --output crates/trans-epub-core/assets/fonts/TransEpubMono-Regular.subset.ttf`（一次性/再生成，非门禁；溯源见同目录 NOTICE.md） |
| [gen-pdf-fixtures.py](gen-pdf-fixtures.py) | 再生成 pdf 前端 fixture PDF 语料（fixtures/pdf/ 十二书：golden/stress/zh/garbled/cols/scan/nobm/decor/junk/overlay/foot/mt + multi 负例；reportlab invariant 模式字节确定，drawImage 走 ImageReader 按像素摘要命名 XObject、换 cwd 再生字节不漂） | `uv run --no-project --with reportlab python scripts/gen-pdf-fixtures.py`（一次性/再生成，非门禁；**必须 Windows 侧 uv**——WSL apt reportlab 4.1 挂 CJK 字体 family mapping；裸环境缺 reportlab 需 --with；产物字节已入库钉死，重生成既有书字节不变，连字与 CJK 字体按平台候选探测） |
| [check-links.py](check-links.py) | docs/（+cairn/）链接存在性与锚点一致性校验：递归含子域，跳过存档目录与 `{{…}}` 模板令牌 | `python scripts/check-links.py`（文档门禁） |
| [check-frontmatter.py](check-frontmatter.py) | docs/ frontmatter 必填 4 项（type/status/summary/updated）与 status 枚举校验 | `python scripts/check-frontmatter.py`（文档门禁） |
| [check-markers.py](check-markers.py) | 方案状态标记校验：行内简记=链接形、块记=小标题+callout 结构 | `python scripts/check-markers.py`（文档门禁） |
| [check-commit-msg.py](check-commit-msg.py) | 提交信息 Conventional Commits 格式校验 | `.githooks/commit-msg` 钩子调用（手动：`python scripts/check-commit-msg.py <msgfile>`） |
| [wsl-sync.sh](wsl-sync.sh) | Windows 仓库树 → WSL 副本同步（Defender 误报时代全部构建/测试走 `/root/trans-epub` 副本，cairn/wsl-environment.md 教训 15/18；副本无 .git） | `MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 bash /mnt/d/<仓库>/scripts/wsl-sync.sh`（`TRANS_EPUB_WSL_DST` 覆盖副本路径） |
| [wsl-gate.sh](wsl-gate.sh) | WSL 全门禁：同步 → fmt --check → clippy -D warnings → 全量测试 + 通过总数（GATE-GREEN/RED）；WSL 工具链 = CI stable 口径，fmt 先在 Windows `cargo fmt --all` 对齐 | 同上调用形式 `scripts/wsl-gate.sh`（约 1 分钟；代码门禁的本机标准路径） |
| [wsl-test.sh](wsl-test.sh) | WSL 定向测试：同步后跑 core 指定测试（默认 `-p trans-epub-core`，自带 `-p` 则覆盖） | `scripts/wsl-test.sh --lib -- noise::tests` / `scripts/wsl-test.sh -- behavior::pdf` |
| [wsl-convert-real.sh](wsl-convert-real.sh) | 真书复转带 diag：release 构建 CLI，把 `tmp/forensics-src/<书>.pdf`（untracked ASCII 名拷贝）转到 `tmp/pdf-test/<时间戳>/`（.epub + .diag.log） | `scripts/wsl-convert-real.sh <时间戳目录名> [ostep go sa]`；对账口径 60-cli 职责 8 + cairn「diag 工单速查」 |
| [wsl-diag-fixture.sh](wsl-diag-fixture.sh) | 夹具 diag 复核：带 diag 转一本 fixture 并 grep diag 行——证明夹具**真触发了**目标判据路径（行为测试绿 ≠ 路径被触发） | `scripts/wsl-diag-fixture.sh pdf/overlay "p3 (core|text-keep)"` |
| [wsl-mutator.sh](wsl-mutator.sh) | mutator 全量重跑（`-s crates`）+ 聚合（按 `:killed N` 数字摘要求和；关键字逐条计数会重复 2 倍）；约 1.5h，用受管后台任务 | `scripts/wsl-mutator.sh`；`--no-run` 只聚合上次结果 |
| [mutator-survivors.sh](mutator-survivors.sh) | mutator 幸存者按函数聚类（变异形态 old→new），定性边界精度 vs 真覆盖空档；单点以手工注入为准 | `scripts/mutator-survivors.sh [edn 相对 trans_epub_core 路径...]`（默认 pdf 域五件） |
| [pdf-stext-lines.sh](pdf-stext-lines.sh) | PDF 页行几何取证（WSL mutool）：逐 stext 行 bbox/字体/字号/文本——标题上下行距、页脚是否劈成多对象、粗体信号 | `MSYS_NO_PATHCONV=1 wsl.exe -d Ubuntu-24.04 env PDF=/mnt/d/<仓库>/tmp/forensics-src/go.pdf bash /mnt/d/<仓库>/scripts/pdf-stext-lines.sh 18 21`（1 基页号） |

> 检查脚本四件复制自 vibe-project-init `assets/scripts/`（纯标准库、零环境依赖）；钩子薄壳含 python 三级探测（python3→python→`py -3`），全不可用则告警放行。

## 临时探针台账

> 单/双次使用的诊断代码在此记一行（日期/内容/用途/出现次数）；跨会话累计第 3 次必须升级固化进本目录并登记到上表。

| 日期 | 内容 | 用途 | 次数 | 位置 |
|---|---|---|---|---|
| 2026-10-25 | `cdp-driver.mjs`（node:net 手写 WebSocket 客户端 + CDP 驱动，约 200 行） | 驱动 Readest WebView2 调试口做真机抽验 | 3（已固化 → `scripts/cdp-driver.mjs`） | — |
| 2026-10-25 | `shot.ps1`（按 PID 枚举可见顶层窗口 + DPI 感知截图） | SumatraPDF 窗口截图取证 | 2 | `tmp/shot.ps1` |

> 注：tmp/ 在 .gitignore 中，重启/清理会丢；两者若再出现即为第 3 次，从本台账行升级为 scripts/ 正式脚本。
