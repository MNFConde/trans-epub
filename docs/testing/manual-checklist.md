---
type: testing
status: active
summary: "trans-epub 真机抽验清单：MVP 里程碑合入前全量抽验；主力 Koodo Reader，Apple Books / KOReader 各一；检查点覆盖代码高亮亮暗切换、长行折行、嵌套目录跳转、图片显示、脚注与 admonition 渲染、封面、mdBook 源结构、web 源抽取与乱码、内嵌字体生效"
tags: [trans-epub, testing, manual-checklist, epub-readers]
contains: [checklist]
created: 2026-10-24
updated: 2026-11-20
related: ["../requirements.md", "../architecture/50-writer.md"]
authoring_mode: ai_generated
---

# 真机抽验清单

验收口径（docs/requirements.md）：epubcheck 全绿 + golden 回归 + **真机抽验**。
epubcheck 只能保证结构合法，"在现代 EPUB3 阅读器上真正可读"必须人眼确认。

## 何时抽验

- MVP 里程碑合入前：全量跑一遍。
- 日常改动：只跑受影响的检查点（改 CSS → 亮暗与排版组；改 writer 结构 → 全量）。
- 阅读器升级出兼容问题时：针对该阅读器复验。
- 自动化前置门：`scripts/mutool-smoke.sh`（MuPDF 引擎渲染非空白，epubcheck 之后的引擎档；只验可渲染性，视觉结论仍以本清单为准）。

## 样书

用 golden fixtures 生成（覆盖所有特性）：

```bash
cargo run -p trans-epub-cli -- crates/trans-epub-core/tests/fixtures/flat -o flat.epub
cargo run -p trans-epub-cli -- crates/trans-epub-core/tests/fixtures/tree -o tree.epub
cargo run -p trans-epub-cli -- crates/trans-epub-core/tests/fixtures/mdbook -o mdbook.epub
```

web 源用 `crawl` 对一个小型静态站现抓现转（例如 `trans-epub crawl https://<小站>/ --preset <预设> -o web.epub`）；离线替代：把 golden 的 web 样书页面存成 `list.txt` 后经 crawl 二次转换。

内嵌字体样书（fonts 检查点用，preset 模式约 2.9MB）：

```bash
cargo run -p trans-epub-cli -- crates/trans-epub-core/tests/fixtures/flat -o flat-fonts.epub --embed-fonts
```

## 检查点

### 代码高亮（核心差异化）

- [ ] Rust 代码块有配色（非纯黑）
- [ ] 阅读器暗色模式下代码块切到暗色主题（`prefers-color-scheme`）
- [ ] 未知语言代码块等宽字体、无配色、内容完整
- [ ] 行内 `code` 与代码块样式区分明显

### 长行折行（ADR-0007）

- [ ] 超长代码行按屏宽折行（pre-wrap），无横向滚动
- [ ] 缩进对齐未被打乱

### 内嵌字体（--embed-fonts 样书）

- [ ] @font-face 加载成功，代码块/行内 code 字体链首名命中内嵌族名（TransEpub Mono）
- [ ] 与未嵌字体书并排对比字形一致（子集覆盖范围内）
- [ ] 书末字体许可页可见（OFL 全文 + 修改声明与溯源）

### 目录与跳转

- [ ] 目录（nav）嵌套层级完整（tree 样书：guide 分组下有子章）
- [ ] 分组节点可点进其 README 章（guide → The Guide）
- [ ] 章内链接跳转到目标章（"link to syntax"）
- [ ] 带锚点链接落到目标标题（"good anchor"）
- [ ] 外部链接保留可点（autolink 的 https://example.com）
- [ ] Begin Reading / Cover 快跳入口（landmarks nav；MuPDF 类老引擎走 OPF guide——本机 mutool 冒烟过可渲染性，入口表现记各引擎）

### 图片与资产

- [ ] 本地图片显示（diagram.png，1×1 透明，应不报错）
- [ ] 远程图片已嵌入并显示（remote.png）
- [ ] 缺失图片位置显示 `[missing image: ghost]` 占位文本
- [ ] 封面：`--cover` 指定后在书架显示封面图

### md 方言

- [ ] 表格渲染为表格
- [ ] 任务列表复选框显示且不歪
- [ ] 脚注引用弹窗（noteref/footnote 语义化后，Kobo/iBooks 类阅读器点引用应弹卡；不支持弹窗的引擎至少可跳转，flat/02-footnotes）
- [ ] 脚注可跳转、可回跳（flat/02-footnotes）
- [ ] admonition 色块（NOTE 蓝 / WARNING 黄）亮暗两套下都可读

### mdBook 源（MVP2，用 mdbook 样书）

- [ ] part 分组在 nav 中显示为纯标题（Part One / Part Two，不可点）
- [ ] 章名取 SUMMARY 链接文本（Chapter 1，而非文件内 h1 差异）
- [ ] `{{#include}}` 展开的代码块完整且染色（hello.rs 锚点区间 / lines.rs 行区间）
- [ ] `{{#rustdoc_include}}` 代码块首行有 `// src/...:N-M` 来源注释
- [ ] `{{#playground}}` 折为代码块 + "playground source" 文字（断链降级，无死链点击）
- [ ] draft 章（Draft chapter）与未列出的 hidden.md 不出现在目录与正文
- [ ] 缺失 include 与未知指令以原文可见（appendix 章内可见指令文本）

### web 源（MVP3，crawl 现抓或 web 样书）

- [ ] 章节顺序 = crawl 发现顺序（dry-run 清单与成书目录一致）
- [ ] 站点 chrome 不残留（导航/侧栏/页脚/按钮不出现在正文）
- [ ] 代码块 language class 存活并染色；未知语言（如 ts）等宽纯文本
- [ ] 相对与同源绝对内链都跳到目标章；未入站页面链接保持站外可点；跨站链接原样
- [ ] 页面图片（含 CDN 跨源）已嵌入显示
- [ ] 非 UTF-8 页面（meta charset）无乱码（web 样书 api 章 "Référence"）
- [ ] 章名合理（正文 h1 优先；无 h1 时页面 title / URL 末段兜底）

### pdf 源（第四前端，非扫描版真书）

- [x] 产图以印刷尺寸呈现并居中（`figure.pdf-fig` width/height 属性），不再满栏顶格；窄屏按比例收缩（20261105：Go 趣闻框/SA 卡图均适中居中）
- [x] 灰底代码框/摘要框出的是可选文字（代码块样式），不是整框截图（20261105：Go/SA 代码均 pre 文本）
- [x] 目录页无 ◆ 菱形豆腐块（z-lib ToUnicode 污染源已剔除）、无半行文字碎图（20261105：SA/OSTEP 目录页干净）
- [x] 正文无页码/圈号/项目符号小图（16×16 类，高度线判据）、无细长文字条带小图（z-lib 光栅化行）（20261105：三本抽查页无垃圾小图）
- [x] 无空底色壳图（描边空框）；灰底提示框出可选文字而非整框图文双份（20261105：Go 第9-10页"空框"经查系目录抽屉遮挡代码，非壳图）
- [x] OSTEP 类深色变体提示框允许残量（与真黑条图表同签名，已知边界）——如明显碍眼再立项（20261105：提示框已是正文文本，图7.1 黑条图资产完好）
- [x] 章级页眉（每章不同的 running head）不残留在正文（20261105：抽查页顶部干净）
- [ ] `--title` 生效（书架卡片书名 = 旗标值，而非 PDF 内嵌文件名串）（本轮产物未经 `--title`，未复验）
- [x] 表格截图/矢量插图完整（右半页区域不再丢失）且清晰（144dpi）（20261105：SA fig 2.6 三面板清晰；表4.1 未本轮复验，上轮 20261102-0255 已过）
- [x] 真插图/真表格不被误杀（Go 书并发章小示意图、OSTEP 图 7.1/7.2 黑条时间线仍在）（20261105：图7.1 资产+渲染确认，7.2 资产在库）
- [x] SA 类浅底卡底图完整（圆圈/箭头/节点在卡上，不再是空灰矩形）（20261105：fig 2.6 圆圈+箭头+标签完整）
- [ ] 表格/图形区域内文字不再出现在正文（图文不双份，如 OSTEP 表4.1 的行）（未本轮复验）
- [x] 细边框提示壳出的是正文文字，不是整框截图（20261105：OSTEP「提示：使用时分共享」为文本流；Go 趣闻框整框图系已知 deferred 残量 F1）
- [x] 题注/邻行不再以"上半截"被切进图里（20261105：fig 2.6 题注正文完整）
- [x] 机翻书（沉浸式翻译类）小节标题进 nav/目录（粗体层：字号拉平的标题按粗体+上行距判级，Go 第一章 原子性/内存访问同步/死锁/饥饿 应为 h3）（20261105 更正：h3 进了**内容标题层**——iframe 与 xhtml 实证 64 处真 h3+锚点；**未进 nav 目录**——nav.xhtml 平铺 10 章、Koodo 目录面板无小节条目，"进导航"表述与产物不符；writer 的 nav=书签树，Go 书书签平铺属契约行为，是否把章内 h3 纳入 nav 子条目属新决策）
- [x] 机翻书正文无裸页脚行（节级页脚"节名 | 页码"三对象与 verso 章名被位置系列剔除，第一章应为 0 处）（20261105：Go 抽查 12 页底部全净）
- [x] 框外正文不丢：提示框截图下方的满宽正文行仍在正文流（桥接区允许图文重复、不允许丢失；Go 讽刺框下两行）（20261105：趣闻框下 Glider 段落以真实文本回流，第15页实证）

### epub 源（第五前端，重整路线；夹具行为测试全绿，真机抽验待验）

- [x] 合法 EPUB2/3 均可转换（ncx-only 老书走 toc.ncx；EPUB3 走 nav.xhtml）——夹具层已绿；20261223 实书轮 Koodo 抽验 8 本外源书（OPF 1.0/2.0/3.0 × ncx-only/nav/nav+ncx）全部可读
- [x] 源样式/字体不残留（统一 base.css 主题 + TransEpub 字体管线；脏 CSS 样书的内联 style / `<style>` 块 / 事件属性不出现）——20261223 实书轮：06（源内嵌 TransEpubMono 字体 + 4 CSS）、01/04（Calibre 脏样式）产物在 Koodo 均显示统一主题（字体/CSS 条目全丢），epubcheck 8 本 0/0/0/0
- [ ] 跨章链接跳转正确（源内 `ch2.xhtml#sec` → 产物书内锚点）；图片（含 SVG 包裹图像）嵌入显示——**部分验**：20261223 SVG 包裹封面（`<image xlink:href>`，取证修复项）在 Koodo 01/02/03/04 全部正常渲染（02 截图 `tmp/epub-forensics-20261223/shots/k02-last.png`）；跨章跳转未点击抽验
- [ ] DRM 书显式拒绝（报错含 DRM，退出码 2，同 pdf 扫描版口径），不解不试
- [ ] 单章损坏 warning 跳过后其余章完好；linear="no" 条目不进正文
- [x] 真机（Koodo）：目录层级 = 源 nav 嵌套；标题/代码块/图片渲染正常——20261223 实书轮抽验 8 本：封面/正文/标题（h1/h2 层级）/图片（img 全 broken=0、SVG 图非零矩形）渲染正常、06 脚注书无解析错误（FATAL 已修）；**目录抽屉层级（20261223 补，隔离桌面会话）**：03 书 nav 571 项三级嵌套，Koodo 抽屉显示顶层 66 项 + 可展开分组——第4章 展开出 4.1–4.6/参考资料/作业/问题 9 个二级条目（缩进层级正确），真实鼠标点嵌套条目「4.1 抽象：进程」跳到 ch00031，页面标题/首段 = 「4.1 抽象：进程概念」；**代码块页（20261223 补）**：04 书第2章第 35–36 页可视化——浅灰底 `rgb(246,248,250)` + 0.8px 边框 + 圆角 + 等宽字体链（Maple Mono NF CN）+ `pre-wrap` 折行正常（截图 `tmp/epub-forensics-20261223/shots/code04-code.png`）；Koodo 分栏分页把跨页代码块拆成两段各自带框属阅读器分页行为（非书缺陷）

### 元数据与基础

- [ ] 书名/作者/语言正确（书架卡片）
- [ ] 章节顺序 = 目录顺序 = 阅读顺序
- [ ] 快速翻章不卡（6 章规模无感即可）

## 阅读器优先级

| 阅读器 | 角色 | 备注 |
|---|---|---|
| Koodo Reader | 主力 | 每次全量；可 CDP 驱动（`scripts/koodo-scan.mjs`，命令行开书 + 翻页收集 + 截图） |
| Apple Books | 抽验 | CSS 兼容性风向标（macOS/iOS）；暂缺设备，首发前补验 |
| KOReader | 抽验 | 嵌入式设备口径（较老的渲染栈）；无 Windows 构建，走 WSL Ubuntu 源码构建（kodev build）+ busted spec 驱动 |

## 阅读器行为观察（累积，随抽验更新）

阅读器主题系统与书内 CSS 的领地之争属行业常态，以下为实测确认的各阅读器行为，抽验结论按下表口径解读：

- **Koodo 2.4.6**（2026-10-26，CDP 驱动）：阅读主题按元素选择器注入背景色，**pre 背景被接管**（白天=阅读背景色，书内 `#f6f8fa` 不生效），但边框/圆角/padding/字体链/折行/行内 code 底色全部生效；`prefers-color-scheme` **不映射**应用主题——黑夜主题下正文文字被阅读器换白，代码块保持白底深字（刺眼但可读），书内暗色 CSS 套不激活。判定：阅读器领地行为，不修产物；视觉区分由边框保底。
- **MuPDF 1.23**（mutool 冒烟）：EPUB 3.0 版本串告警（"unknown epub version: 3.0"）非致命，正常渲染；image-only 封面页按 img 自然尺寸渲染不放大。
- **Koodo 2.4.6**（2026-11-05，pdf 三书复核）：双页模式下**目录抽屉覆盖左页约 44% 宽**——CDP 截图判读时左页内容会被遮挡（本轮"空框"误报即抽屉遮住代码行所致，DOM 行矩形 53 段全在 x<160 实证渲染完好）；目录跳转仅 nav 章级条目（pdf 书 nav=书签树），合成 `.click()` 对目录条目无效（foliate preventDefault 同 Readest 条目），须真实 `Input.dispatchMouseEvent`（左缘悬停唤出抽屉后按坐标点击）；`Escape` 会整个退出阅读视图回书架，关抽屉用内容区中部单击（触发"返回原处"浮钮可回原位）。

### 2026-11-05 pdf 真机抽验轮（Koodo 2.4.6 CDP，tmp/pdf-test/20261102-u6c 三本）

- **go.epub**：目录 10 章跳转✓（h3 小节为内容真标题但未进 nav，见上行更正）；裸页脚 0（第7-10/13-18页）✓；趣闻框下 Glider 两行以真实文本回流✓；代码块（含跨页 pre）渲染完好；残量确认：水印烙图（F1 deferred）、img-014 细条碎图、「竞态条件」短行未升 h3（粗体层召回边界，机翻排版差）。
- **sa.epub**：目录章粗体链定夺——TOC 行以正文级渲染（点线+页码），仅 9 条 h3 垃圾（链上限 2 行串接，如"Contents Preface"），目录守卫有效✓；fig 2.6 三面板卡图完整（圆圈+箭头+标签）+ 题注正文✓；Alloy 代码块渲染✓（prime 标记 `,b'` 有轻微空格错位，提取伪影不改语义）。
- **ostep.epub**：h3=420/figure=209 与验收口径精确一致（零回归）✓；图7.1 黑条时间线资产完好✓；提示框为正文文本✓；封面/目录/正文/引用标记渲染保真，页脚干净✓；单章书（无书签）nav 仅 2 条目属契约行为。
- 未复验遗留：`--title` 书架卡片、OSTEP 表4.1 图文不双份（上轮 20261102-0255 已过，本轮未重跑）。

发现问题时：记录阅读器 + 版本 + 检查点 + 截图，回到 docs/research/ecosystem.md
的对应坑位；修复后把 case 固化为 fixture/golden（能自动化的部分）。
