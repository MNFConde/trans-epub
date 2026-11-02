# trans-epub 协作规则

trans-epub —— markdown / mdBook / 静态文档站 / 非扫描版 PDF → EPUB3 转换器，差异化是"编程文档保真"（构建期语法高亮、代码长行处理、mdBook 语义、链接改写）。当前状态：MVP1–MVP3 已落地、门禁全绿；发布前质量补强全部完成——真实站实抓、内嵌字体管线（TransEpub Mono/OFL 义务）、产品观察打磨、mutool 引擎冒烟门（scripts/mutool-smoke.sh）、真机抽验三档全过（Koodo 2.4.6 CDP 驱动 + KOReader WSL 构建 headless 渲染 + mutool 引擎）；License AGPL-3.0-only（ADR 0012）、分发 GitHub Releases 且 crates.io 暂缓（ADR 0013），用户手册 `docs/guide/` 与根 README 就位（仓库地址已补全）；测试补充战役与发布前测试收尾均收口（2026-10-28：163 测试全绿，CommonMark 0.31.2 spec 652 例批测、fuzz 正式一轮抓真缺陷三处已修——ttf name 表两处越界 panic、千层深目录栈溢出、ttcf 集合头 panic；覆盖率行 82.3%/分支 66.5%；测试组织细则 docs/testing/organization.md）；落盘原子化已落地（2026-10-28：tmp+rename+fsync，断电/被杀永无半成品，故障注入面 TRANS_EPUB_FAULT + 真 kill 测试，口径 60-cli.md 职责 6）；**v0.1.0 已首发**（2026-10-29：仓库 github.com/MNFConde/trans-epub，CI 门禁流水线（fmt/clippy/test/mutool 冒烟/文档三脚本 + MSRV 1.85 门）与 Releases 流水线（tag → 六目标构建+冒烟 → 资产上传 → 自举烟测）全绿，六平台预编译二进制发布且六目标构建冒烟与 golden 字节一致；首发抓到并修复跨平台确定性缺口——zip central directory system 字节归一 Unix(3) + .gitattributes 全仓 LF，契约口径 20-core.md/50-writer.md 先行，165 测试全绿）；故障上报模块落地（2026-10-30：三接收点统一实施——ProgressSink::warning 实时镜像 / BuildReport 权威汇总 / Result 致命轨，core reporter 单点收敛、pass 走 PassCtx.reporter、前端在入账合并点镜像（防 probe+load 双推），CLI stderr 实时行 + format_warning 格式单一源，退出码复核维持 0/1/2，fonts 六处失败点扩码 FontFallback，两路一致 core+e2e 双层钉死，176 测试全绿）；工具链体检复核收口（2026-10-31：ub-mode 四件套体检报告（tmp/toolchain-audit-2026-10-31.md，untracked）唯一红测试定性为**环境问题**——WSL 本地代理 + reqwest system-proxy + env NO_PROXY 不认 `127.*` 通配，回环 mock 流量被代理"洗"成 502；修复=PoliteConfig.respect_system_proxy（默认 true，口径 40-fetch.md）+ 契约测试显式脱离代理 + ci.yml proxy-immunity 死端口代理回归 job，polite.rs 提取 get_with_retry，变异复核 A 类缺口补测 + C 类证实快照污染，192 测试全绿）；EPUB 输出增强三件落地（2026-10-31：全在 writer 层前端零改动——脚注 epub:type 语义化 / landmarks nav + OPF guide / base.css 断词断页配 lang 属性；epubcheck ALL GREEN、真机抽验点记 manual-checklist 待真机）；**pdf 前端落地（2026-10-31：第四前端，非扫描版重排）**——引擎 mupdf git 钉版（messense d03a171，捆绑 MuPDF 1.27 C 源自包含构建 + base14-fonts feature 必开；pdfium 否决因 musl 无 .so）；frontends/pdf/ 五模块（extract/restore/noise/structure/graphics）：书签分章、字号相对聚类标题、等宽聚类代码块、XY-cut 阅读顺序、断词/连字/CJK 空格纪律、页眉页脚跨页剔除、表格/矢量区域截图降级、GoTo→锚点、乱码防线与扫描版致命轨；WarningCode 扩 5 码；golden 第 6 本 pdf.epub（Windows/musl-Linux 字节一致，含重渲染 PNG）；epubcheck 六本 ALL GREEN；夹具六书入库（scripts/gen-pdf-fixtures.py）；musl 交叉实证（musl-gcc + 宿主 g++ 编宏裁空 C++ stub + bindgen 补 musl/GCC include，release.yml 已落）；crapper load 59.6→9.3、mutator/dryer 复核、209 测试全绿 + mutool 冒烟 6 本全绿；构建前提（libclang/MSVC C++）落 guide/install.md；mutator 全量重跑收口（2026-11-01：406 位点 401 杀死/0 幸存/5 未覆盖——四处真实行为空档补测，nobm 无书签样书 + report_failed_pages/inline_html/flows_of_chapter 单测，237 测试全绿）；实书三本修复轮落地（2026-11-01：三本真实书籍实读驱动六件修复——图形装饰过滤两判据（浅底纹主导亮度带 ≥192/同位水印跨页重复 ≥max(3,60% 页数)，PdfDecorSkipped 扩 6 码）/乱码剔除制（U+FFFD 与私用区提取层剔除计数，pdf-garbled-text 语义细化）/噪音章界桶口径（桶内 max(3,60% 桶页数) 追加于全书口径）/pdf 元数据配置优先（反 md 序：pdf 内嵌 Title 惯用文件名不可作权威，reportlab 占位串过滤）/产图印刷尺寸规格（figure.pdf-fig + width/height 1pt=1px，base.css 居中收缩兜底）+ 区域截图渲染 72→144dpi 潜伏 bug 修复（crop 坐标倍率与渲染不同源，右半页区域曾被静默丢弃——decor 夹具首次覆盖该路径暴露）；夹具八书 +decor；WarningCode 扩至 6 pdf 码；mutator 终验 448 位点 446 杀死/2 幸存/0 未覆盖（99.6%），幸存者注入法定性：noise bucket_of 边界补测杀死、collect_chars 链接 ±1pt 容差/无字体回退为引擎粘合层接受残余，mutator 特判修正为按模块名 tests（geometry_tests 命名曾产生 34 假幸存）、逐位点判定两向有噪声以手工注入为准（沉 cairn/pdf-frontend.md）；夹具八书 + 行为 14 条 + 单测全绿，真书验收 ◆ 清零/页眉残留 0/OSTEP 11.2→6.95MB/epubcheck 全绿，Windows Defender 误报 build-script exe（Alabat.gen）本轮构建/测试/mutator 全走 WSL 副本）；**非内容图形过滤轮落地（2026-11-01：实书复验四类漏杀收口）**——嵌入位图高度过滤 ≤32pt（页码/圈号/文字条带；坑：过滤必须位于区域检测**之后**，先删会让 diff_grid 失去掩膜对象、小图像素反被截图）/区域装饰过滤改占比制（light_frac ≥0.9 替代组件最小带，1px 描边不再击穿）+ 实心文字框判据（painted≥0.7 且 char_cov≥0.35）+ 实心浅底框判据（painted≥0.7 且 light≥0.75，不限文字量——OSTEP 灰底框实测 char 仅 ~0.2：框内文字大半路径绘制）+ 区域高度线 32pt（区域/嵌入同一条线，实书垃圾带 h≤24、合法插图 h≥40）；PdfDecorSkipped 语义扩为非内容图形剔除汇总单条 warning，契约 10-contracts 结构重建条四判据口径先行；夹具九书 +junk（几何要点：框间距 ≥2 网格否则 8pt 连通合并稀释判据）；实书验收 img Go 1163→306 / SA 237→97 / OSTEP 348→197、h≤32 垃圾 Go/SA 归零、体积 Go 7.05→4.33MB / SA 1.05→0.90MB、epubcheck 三本 ALL GREEN，产物按时间归档 tmp/pdf-test/<时间戳>/；残量边界：OSTEP 深色变体提示框与真黑条图表（图 7.1/7.2）同签名不追加判据；WSL 资源限制落地（.wslconfig memory=8GB/processors=4/swap=2GB + 全程命令级 -j2）；mutator 全树首轮真快照 1062 位点 759 杀/303 幸存（幸存系全库既有边界缺口集中区而非本轮回归——本轮新增判据 0 幸存、char_coverage 守卫/夹取补 3 测，上轮 448 记账系窄域口径，分批猎杀候选沉 cairn）；区域与正文互斥轮落地（2026-11-02：Koodo 真机复核七类问题→取证五缺陷+一文件因素全收口——区域文字剔除（行∩区域 ≥0.7 剔出正文流）/裁剪 bbox 行让位（不截半行）/重叠去重（A⊇B 丢 painted 稀者）/边框环判据⑤（ring≥0.7 ∧ interior≤0.25）/近全浅色图像块降级（min-ch≥192 占比≥0.95 不提资产不进掩膜）/判据①③深墨守卫（①dark_frac<0.001 像素级；③inner_ink_structs 过半贴环不计——SA 圆圈离边 4pt 落外环 8pt 格带的实证修正）；DiagSink 维测日志（--diag/TRANS_EPUB_DIAG → <输出>.diag.log：判据逐件裁决/snap/剔除/去重/降级/per-pass 耗时，60-cli.md 职责 8）；契约先行（LoadEnv.diag 面+互斥四口径+守卫两度同步）；夹具十书 +overlay；实书验收 img Go 306→82/SA 85+四卡完整复活/OSTEP 214，表4.1/4.2 题注正文+表行不双份+图无截半行、epubcheck 三本 ALL GREEN、Go 4.33→1.58MB、六本 golden 字节零变化；mutator 全树重跑对齐 crates 域口径 1326 位点 893 杀/386 幸存/47 未覆盖（幸存系新增纯函数边界精度缺口同上轮 303 性质，分批猎杀 deferred；全树 1845 含 scripts mjs 477 无测试位点系口径污染弃用）；_deferred_ Go 图1-1 水印桥双 figure 与讽刺框图内呈现（F1 盗版水印残量）、水印页 2 碎图、全树幸存者分批猎杀）；机翻 PDF 取证轮（2026-11-02，只读取证无代码：Go 源实为**沉浸式翻译机翻重排 PDF**——水印=其圆角 logo 章（前述"盗版水印"更正），排版差与水印同根异机制——标题字号拉平致全书 h3 go=1（sa=17/ostep=420）、节级 recto 页脚漏网 7 处（频次 ~30% 桶页数过不了 60% 线）、漏翻残片与标题误译（Livelock→死锁，epub 两处「死锁」系源文如此提取忠实）；新发现讽刺框截图吞框下两行正文且被互斥剔除只存图内（桥接区重复变丢失）；源文件类归 AI 校对（cairn/pdf-residuals.md R1/R2 追加更正、R4 重定性、R4c/R5 新增），三处可代码化缺口（标题粗体/行距信号、页脚频次陷阱、剔除丢失防线）登记 todo 触发驱动）；下一步：Apple Books 真机补验（暂缺设备）+ 增强三件与 pdf 真机抽验（Koodo 复核 tmp/pdf-test/ 最新夹）。

## 阅读顺序

1. 先读本文件（项目约束起点）。
2. 仓库存在 `cairn/` 时，先读 `cairn/RULES.md`（知识沉淀规则与完成回复门）；否则跳过。
3. 目录级约束：`docs/AGENTS.md`、`scripts/AGENTS.md`、`crates/AGENTS.md`，读取对应目录文件时自动生效。
4. 按需读 `docs/README.md`（文档地图）与 `cairn/ROADMAP.md`、`cairn/LOG.md`（存在时）。

## 文档协作规则

- 改动前判断用户要「讨论/建议」还是「直接改」；说"先看看/先评估"时先给分析，不直接重写正式文档。
- 纠正过往判断时追加更正说明，不悄悄覆盖。
- 未经确认的判断不写成既成事实。

## 协作约定

- 与用户交流一律使用中文。
- 指令若与仓库文档（`docs/`）或既有约定不符：先指出冲突点、说明取舍，再执行。
- 项目状态变化时同步更新本文件状态段。
- 契约/接口类事实变更：先改 `docs/architecture/10-contracts.md`，再动代码。

## 仲裁（skill 冲突裁决）

- 优先级：**项目内实际约定 > 项目级 skill > 全局 skill > 通用规范集**。
- 语言规范以 rust-* 系列 skill 为准；知识/教训沉淀唯一走 cairn（存在 `cairn/` 时）。
- **AGENTS.md 是本项目 tracked 资产**：任何 skill 只追加节、不独占文件，不得将其移出 git——隐私需求按内容拆分到 untracked 侧。

## 质量约束

- 代码门禁：`cargo fmt --check` → `cargo clippy -D warnings` → `cargo test`。
- 产物验收：epubcheck 全绿（`scripts/epubcheck.sh`）+ golden 字节回归（`UPDATE_GOLDEN=1` 再生，diff 人工确认）+ 真机抽验（`docs/testing/manual-checklist.md`）。
- 提交信息遵循 Conventional Commits（类型: 主题，正文解释为什么）；`.githooks/commit-msg` 钩子强制格式（新克隆一次性安装：`git config core.hooksPath .githooks`）。
- 文档门禁：`python scripts/check-links.py` / `check-frontmatter.py` / `check-markers.py` 对 docs/ 全绿（台账见 `scripts/scripts.md`）。
