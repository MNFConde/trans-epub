---
type: architecture
status: active
summary: "trans-epub 公共契约：输入源两形态（Vfs/Pages）、前端 trait（probe/load 分离）与前端义务清单、pdf 前端设计要点、epub 前端契约（2026-11-19 实施定稿：三口径 + zip 双层安全 + DRM 判据细化 + 内部路径编址）、IR 枢轴 BookDraft 及其不变量、SourceKey 规范化、输出（Writer/BuildOutput/BuildReport）与 EPUB 输出增强三件、错误双轨与故障上报三接收点、进度与取消、ResolvedConfig；契约 crate 的归属判据与稳定性变更流程"
tags: [trans-epub, architecture, contract, ir, source, frontend-trait]
contains: [design, contract]
created: 2026-10-24
updated: 2026-12-24
related: ["../requirements.md", "00-overview.md"]
authoring_mode: ai_generated
---

# 公共契约（trans-epub-contract）

## 定位与归属判据

契约 crate 只放**类型与 trait**，无实现逻辑，依赖仅限 serde / url / thiserror 一级。

**归属判据：会被 core 之外的 crate 实现或消费的进契约；只在 core 内部流转的不进。** 据此：

- 进契约：Source、Vfs、RelPath、FetchedPage、Fetcher（fetch crate 要实现）、Frontend（未来可能有 out-of-tree 前端）、IR（服务要读 Outline/Report）、Writer、ProgressSink、BuildError / Warning、ResolvedConfig。
- 留在 core：**Pass trait 与 DOM 类型**。pass 需要 DOM，而 DOM 库（scraper/html5ever）是重依赖——若进契约，fetch 为实现 Fetcher 就得陪绑整个 HTML 解析栈。第三方扩展 pass 时依赖 core 即可（pass 本来就是转换域的东西）。

IR 是进程内类型，**不做序列化与版本化**；它的"版本管理"就是本文档 + golden 测试。

> 本文中的 Rust 代码是**契约草图**：以字段与语义为准，非最终签名。

## 输入侧：两种源形态

已知的输入格式全部收敛为两种抽象形态：

| 已知输入 | 形态 | 消费前端 |
|---|---|---|
| 散装 markdown（单文件 / 目录 / 目录树） | `Source::Vfs` | md |
| mdBook 项目（book.toml + src/SUMMARY.md） | `Source::Vfs` | mdbook |
| 静态文档站（**已抓取**的页面列表） | `Source::Pages` | web |
| 外置渲染器产物（SPA 预渲染等，三期接缝） | `Source::Pages` | web（复用） |

```rust
/// 一次转换的输入。壳层负责构造：CLI 用磁盘/采集结果，服务用上传内容。
pub enum Source {
    /// 文件树形态（散装 md / mdBook 项目）
    Vfs(Arc<dyn Vfs>),
    /// 页面列表形态（静态站 / 外置渲染器）；**顺序即书序**，由采集方负责
    Pages(Vec<FetchedPage>),
}

/// 归一化相对路径：'/' 分隔、UTF-8、无 `..`、无盘符、无前导 '/'。
/// 安全规则：任何来自输入的路径必须经它校验后才能进 Vfs（防路径穿越）。
pub struct RelPath(String);

pub trait Vfs: Send + Sync {
    fn read(&self, path: &RelPath) -> Result<Vec<u8>, VfsError>;
    fn exists(&self, path: &RelPath) -> bool;
    /// 递归列举全部文件（含大小：供上限检查与结构探测）
    fn walk(&self) -> Result<Vec<FileEntry>, VfsError>;
}

pub struct FileEntry { pub path: RelPath, pub size: u64 }

/// 已抓取的页面。抓取发生在 core 之外（fetch crate / 未来服务）。
pub struct FetchedPage {
    pub url: Url,              // 规范化后的绝对 URL，无 fragment
    pub body: Vec<u8>,         // 原始字节，编码由前端处理
    pub content_type: String,  // 如 "text/html; charset=utf-8"
}

/// 远程资源获取口：pipeline 拉远程图片时使用。
/// robots/限速/缓存/代理全部是实现的事（fetch crate / 服务自带实现），core 只管调用。
pub trait Fetcher: Send + Sync {
    fn fetch(&self, url: &Url) -> Result<FetchedPage, FetchError>;
}
```

要点：

- **web 输入是"已抓取"的**。core 不含任何爬取逻辑；`Pages` 的顺序就是成书顺序，页面发现与排序质量是采集方（CLI 的 crawl 命令 / 服务）的责任。
- `Fetcher` 是同步 trait（core 是同步内核）；异步实现由服务侧用 `spawn_blocking` 适配。
- **`Fetcher` 的职责止于传输与发现**：产出原始字节，不做内容理解——正文抽取、编码判定、站点适配全在 core web 前端。站点适配（预设 / `selectors` / `strip`）的单一事实源是 `WebCfg`（数据），不随 Fetcher 实现走：CLI 与服务可各换采集实现，抽取规则永远只有 core 一套。
- **`fetch_direct`（2026-10-26 增）**：用户明确点名的单资源获取（封面图 / 钉版字体下载等）——trait 默认实现 = `fetch`（对实现零破坏，mock/服务实现自动兼容）；`PoliteFetcher` 覆写为跳过 robots 检查（robots 管的是"爬虫发现式抓取"，用户点名的 URL 不属此类；github.com robots 禁 release 资产路径曾致 exact 字体下载被误拒）。限速 / 重试语义不变；`max_bytes` 参数是调用方的显式上限提示（钉版字体 zip ~140MB 高于常规资产限额），`None` = 实现自身默认。
- 离线模式不是 Fetcher 的事：`AssetsCfg.remote = false` 时 asset-resolve pass 直接跳过远程拉取并降级。

## 前端契约：probe / load 分离

```rust
pub trait Frontend: Send + Sync {
    fn name(&self) -> &'static str;   // "md" | "mdbook" | "web" | ...
    /// 能否识别该源；能识别则给出章节清单预览（不做内容转换）。
    /// 带 config：结构声明覆盖（声明 > 探测）在 probe 就要生效，
    /// dry-run 才能反映真实书序。
    fn probe(&self, source: &Source, config: &ResolvedConfig) -> Probe;
    /// 归一化：源 → BookDraft。顺序与嵌套在此定死。
    fn load(&self, source: &Source, env: &LoadEnv) -> Result<BookDraft, BuildError>;
}

pub enum Probe {
    NoMatch,
    Matched { outline: Outline },
}

pub struct Outline {
    pub kind: &'static str,            // "md-file" / "md-flat" / "md-tree" / "md-declared" / "mdbook" / "web" / ...
    pub items: Vec<OutlineItem>,       // 嵌套清单
    pub warnings: Vec<Warning>,
}

pub struct OutlineItem {
    pub title: String,
    pub source: SourceKey,             // 指向章节来源（诊断 + GUI 勾选剔除的定位键）
    pub children: Vec<OutlineItem>,
}

pub struct LoadEnv<'a> {
    pub config: &'a ResolvedConfig,
    pub progress: &'a dyn ProgressSink,
    pub diag: Option<DiagSink>,   // 维测日志 sink（None = 关闭）
}

pub type DiagSink = std::sync::Arc<dyn Fn(&str) + Send + Sync>;
```

`diag` 是**维测日志通道**（2026-11-02 增），与容忍轨 warning 通道完全独立：warning 进 `BuildReport.warnings` 参与 `--strict` 判定，diag 只被壳层写成日志文件，绝不进 warnings vec、不参与任何判定。约定：core 侧只产行级字符串、每行自足可读（落盘归壳层——同"出口适配是壳层的事"分界）；`None` 时零开销（调用点 `if let Some` 短路）。内容口径见 pdf 前端节「区域与正文互斥」与 60-cli.md 职责 8。

分离的理由：dry-run、GUI 结构预览、服务的"先给用户看目录再确认"都只需要 Outline，不应付出整书转换的代价。probe 必须廉价（只看文件名/URL 与少量元数据，不解析正文）。

前端优先级 = Converter 的注册顺序（默认 mdbook → md → web → pdf → epub），多个命中取第一个。

### 前端义务清单（load 产出的硬性要求）

1. **干净 HTML**：`Chapter.html` 中无源格式残留——mdBook 指令已展开、markdown 语法已渲染、网页 chrome（导航/页脚/脚本）已剔除。golden 测试守住这条线。
2. **heading 全部有稳定 id**：缺失则生成 slug 并去重（intra-page 锚点链接依赖它）。
3. **引用保留原样**：`href`/`src` 保持源的相对/绝对原始形式，改写只属于 link-rewrite pass。
4. **顺序与嵌套在 load 时定死**：`toc` 树一旦产出，后续 pass 不得改动。
5. **单项失败 → warning 继续**：绝不因单个文件/页面失败中止，更不允许 panic。
6. **不做通用 HTML 处理**：高亮、链接改写、折行归 pass，前端不做——这是防止职责漂移的关键条款。

### pdf 前端（2026-10-31 契约定稿；非扫描版重排路线）

非扫描版 PDF → EPUB 的**重排路线**（提取文字与插图重建语义，非页面图嵌入）。输入侧第四前端，归一为 BookDraft 后管线（asset-resolve / writer / golden）零改动复用。细节专节 30-frontends.md「pdf 前端」；本节钉跨团队口径。

- **引擎（拍板实证）**：`mupdf` 0.7（messense/mupdf-rs，捆绑 MuPDF 1.27.1 C 源，`default-features = false`——关掉 system-fonts 即无 fontconfig 系统依赖，自包含 C 构建）。依据：AGPL-3.0 与项目同源（ADR 0012）；结构化文本逐字符给出 `char/origin/size/font`（字号/等宽聚类与 XY-cut 的数据面全齐）+ `links()`（URI 与已解析 GoTo dest）+ `to_pixmap`（区域截图）+ `outlines()`（书签树）+ 嵌入图原字节提取。`pdfium-render` 否决：六发布目标各带动态库且 musl 双目标无预编译 .so。构建代价（已实证）：构建期 bindgen → 各平台需 libclang（开发机自装；GitHub runner 预装 LLVM）；Windows 走 MSBuild、Linux 自 make；`Document::from_bytes` 直收字节无需临时文件。
- **probe**：Vfs 源中恰好一个 `.pdf` 文件 → `Matched { kind: "pdf" }`；0 个或 ≥2 个 → NoMatch。Outline = 书签树（无书签单项；解析失败降级单项并收 warning）；probe 不解析页面内容。
- **章节划分**：书签顶层项 = 章（`down` 子树 → TocItem 嵌套），目标页即章起点（XYZ/FitH dest 携带 y 时页内切分，否则整页归新章）；章内标题仍由字号聚类生成。无书签 → 单章，题取 metadata title（空或 `"(anonymous)"` 回退文件名 stem）。`Chapter.source` 一律 = PDF 文件的 `SourceKey::Path`。
- **元数据优先级（2026-11-01 定稿，pdf 特有）**：title/作者/描述取**配置非空值优先**（CLI flag 与 TOML 同字段，flag 后写胜出），回落 PDF 内嵌元数据，再回落文件名 stem。与 md 前端（front matter > 配置）反序：md front matter 是策展元数据，pdf 内嵌 Title 惯用文件名（z-lib 类源即文件名全串），不可作权威。
- **文字复原**：相邻字符 x 间隙 > 0.25×字号 → 插一个空格（两侧任一 CJK 不插）；行尾连字符 + 次行首小写字母 → 去连字符拼接且不补空格；U+FB00–FB06 连字规范化（ﬁ→fi 等）；拼接处 CJK 对 CJK/CJK 对标点不补空格。
- **噪音剔除**：页顶带（y < 8% 页高）/ 页底带（y > 92% 页高）内行的规范化文本（数字 → `#`、空白压缩）跨页出现次数 ≥ max(3, 60% 页数)，**或**在单个章界桶内出现次数 ≥ max(3, 60% 桶页数)（有书签时按顶层书签页界切桶——章级页眉全书占比低，需桶内证据补位；2026-11-01 增桶口径，桶证据与全书证据取并集）→ 判页眉/页脚/页码剔除；总页数 < 3 不启用（证据不足）。剔除量汇总一条 warning，不逐行刷屏。**位置系列（2026-11-02 增，第三路证据）**：**全书**同奇偶页（页索引奇偶）、同带（顶/底）的**最外沿行组**（页面该带最靠外的行及其同档并列行，y 档 = round(y / 2% 页高)）出现页数 ≥ max(3, ceil(0.6×全书同奇偶页数)) → 该系列整体剔除，**不要求文本一致**（节级 recto 页脚文案随小节变、只在单侧页出现——机翻书实测：书签扁平致章界桶 ≤5 页、桶阈值恒落 max(3,…) 的 3 下限，竖线在 3 个 recto 页的桶里被剔而节脚在只有 2 个的桶里漏，文本两路本质是在赌桶边界；位置才是运行元素的稳定签名，分母必须全书同奇偶而非桶内）；候选行组须全部为短行（行宽 ≤ 50% 页宽）且与页内最近其他行的间距 ≥ 1.8×行字号（正文伸进带内时段末短行与上一行是正常行距，运行元素与正文之间是空档——防误杀段末短行；1.8 系真书定标：SA 页眉与下方首行间距 21.1pt / 字号 11 = 1.9 必须过，机翻书段末短行 15pt / 10 = 1.5 必须挡，2.0 时 SA 页眉 682 条里只剔 13 条）；三路证据取并集。每剔一行进 diag 维测日志（`pdf p<N> noise-strip "<pattern>" y=<y> via global|bucket|series`），warning 仍只汇总一条。
- **结构重建**：标题 = 字号相对聚类（正文号 = 按字符数加权众数、0.1 pt 档；候选 = size ≥ 正文×1.08 的短单行（≤120 字符；**2026-11-02 更正：原文 1.15 系文档漂移，代码自定稿起即 1.08**）；候选档位从大到小映射 h1/h2/h3（最多三档）；**粗体层（2026-11-02 增；同日真书定标修订为 v2）**：字号档之外（含被三档上限丢弃的更小候选档——Go 11.6/12.0pt C 头、OSTEP 12pt 子标题、SA 12/14pt 子标题实测都落在第四档起）的粗体独立短行也是标题——非空白字符全粗体 ∧ 非等宽 ∧ ≤60 字符 ∧ 非题注前缀（`^(图|表|Figure|Table|Fig\.)\s*\d`）∧ 非目录条目（行尾纯数字或罗马数字页码）∧ 上行距 > 2×0.6×正文号（或前一行是同链首行，链上限 2 行）→ 层级 = min(3, 字号档数 + 1)；**不看下行距**（v1 曾要求下行距 > 0.6×正文号：机翻重排把标题框紧贴甚至叠进下一段是常态——Go 实测标题 bbox 底 404.2 > 下一行 bbox 顶 402.3，全书 C 头被下行距守卫整体卡死，故撤）；粗体来源 = mupdf `Font::is_bold()` ∨ 字体名（剥子集前缀后）含 bold/heavy/black（机翻重排书把译文回填原文本框致标题字号与正文拉平——Go 书实测全书 h3=1，粗体是仅存的层级信号；上行距守卫把定义项/与上段正常行距相接的标签排除，题注前缀守卫把粗体题注排除，目录条目守卫 + 链上限把目录/书名页整页粗体行列排除——SA 实测曾被串成 200 余个 h3）；粗体层命中逐行进 diag（`heading-bold`），档位表与被丢弃档样本进 diag（`heading-tiers`））；代码块 = 等宽字体名（剥 `XXXXXX+` 子集前缀后不区分大小写含 mono/courier/consol 等）连续行合并 `<pre><code>`；阅读顺序 = XY-cut（横竖交替递归，间隙阈值钉死）；图形区域 = 渲染差分（页 pixmap vs 文字 quad 粗网格掩码的连通域）——横竖长直线占比高判表格 → 区域截图 + 放弃语义重建，否则判矢量插图 → 区域截图；两者都渲染位图入 assets。**装饰过滤（2026-11-01 增，先于落位；同日实书复验增补两判据）**：①浅底 = painted 格中主导亮度带 ≥ 192/255 的**占比 ≥ 0.9**（原"全部格子"口径被 1px 描边击穿——Go 类空壳底色框以深色描边拉低组件最小带逃逸；改占比制后空壳死、深线图表活）**且深墨像素占比 < 0.001**（2026-11-02 增深墨守卫：像素级 min-channel <160 计数——近全浅色卡底上叠矢量发丝线圆圈（SA 类卡底）整卡含真图必须保留（实测深墨 ~0.3-0.5%），纯浅底纹/浅水印深墨为 0 照剔；cell 主导带会把细线吞进浅带，必须像素口径）；②实心文字框 = 区域 painted 格占比 ≥ 0.7 且字符框面积覆盖 ≥ 0.35（渲染稀释实测余量：8pt 格上文字掩膜+抗锯齿把实填框稀释到 ~0.74）（OSTEP 类灰底提示框、表头色条——框内真文字已提取进正文，截图只会图文双份，不截图；真表格是骨架线占比低、图表标签覆盖低，均不命中）；③实心浅底框 = 区域 painted 格占比 ≥ 0.7 且浅带占比 ≥ 0.75 **且内部无大型独立深墨结构**（2026-11-02 增守卫：深墨 4 连通分量**过半格子贴 bbox 外环**者视为壳自描边不计——壳/路径文字底框剔；浅底卡上叠真图形（SA 圆圈离边仅 4pt 也落外环 8pt 格带，按占比不按贴否）留）（灰底提示框/描边空壳，不限框内文字量——OSTEP 灰底框实测字符覆盖仅 ~0.2：框内文字大半路径绘制，判别靠浅底+实心组合；深色线框表 light≈0、疏朗图表 painted 低，均不命中）；④同位重复 = 规范化矩形（8pt 格取整）跨页出现 ≥ max(3, 60% 页数)（页花饰/每页同位水印，含深色）；⑤边框环（2026-11-02 增）= painted 格中贴 bbox 边缘一格外环的占比 ≥ 0.7 且内部（缩进 ≥2 格）painted 占比 ≤ 0.25（Go 类 0.25pt 细边框提示壳——painted 只有边框圈，实心底判据②③天然够不到；框内真文字已提取进正文，整壳剔为装饰、文字照常出正文；真表格内部横线密、内部框图有实元素，均不命中）。命中任一判装饰剔除不截图，正文文字照常从掩码面提取。
- **区域与正文互斥（2026-11-02 增）**：区域截图与正文流互斥，防"图文双份"。①**bbox 行让位**：区域 bbox 与文字行部分相交（该行面积被 bbox 覆盖率 < 0.9）时 bbox 上下沿让开该行（收到行外侧 + 0.5pt 间隙）——裁剪不截半行，题注/邻行不再上半截入图；全含行不让（交剔除）。②**区域内文字剔除**：行 rect 与区域 rect 交叠 ≥ 0.7×线面积 → 该行不进正文流（表格行/图内标签以截图为唯一呈现）；< 0.7 的部分交叠保留。**墨迹核心防线（2026-11-02 增）**：区域核心 rect = 直线 run 骨架 bbox（横 run ≥ LINE_RUN×宽 或竖 run ≥ LINE_RUN×高 的 painted 格并集；无骨架则 = 区域 rect）；行被区域 rect 覆盖 ≥ 0.7 **但**被核心覆盖 < 0.7 且为正文形态（行宽 ≥ 50% 页宽 ∧ 非等宽）→ 仍保留在流（水印桥接撑大 bbox 把框外满宽正文行吞进截图时，剔除会把"重复"变成"丢失"——丢失不可恢复，重复可读可删；短行（图内标签）不受保护仍剔）；裁剪与 bbox 让位仍用区域 rect，**桥接区明示允许图文重复、不允许丢失**。核心 ≠ rect 与保留决策进 diag（`core` / `text-keep`）。③**重叠区域去重**：A ⊇ B（B 面积 ≥ 0.9 在 A 内）→ 丢 painted 稀者（水印/泄漏桥接的 C 形组件 painted 稀、真图框密——密者留）。④**近全浅色图像块降级**：stext 图像块重渲染 PNG 中 min-channel ≥ 192 的像素占比 ≥ 0.95 → 判装饰底图（SA 类 alpha 渐变卡底），不提资产、矩形不进掩膜——卡上矢量发丝线内容正常成区域截图（否则位图单独提为空卡、叠加矢量被掩膜整体吞掉，图形信息双丢失）。剔除/让位/去重/降级决策逐条进 diag 维测日志。**非内容图形高度线（2026-11-01 增，区域/嵌入两路线同一条线）**：放置高度 ≤ 32pt 判非内容图剔除，不进 figure——z-lib 类源把页码/项目符号/文字行画成微型与细长图形，既走嵌入位图路线（实书实测 Go 299 张 16×16 圈号、SA 133 张页码条）也走矢量区域路线（同批 16×16/24×16pt 区域，≥ MIN_SIDE 12pt 可检出）；合法插图实测 h ≥ 40pt。区域装饰与嵌入小图剔除量合并汇总一条 warning（码 `pdf-decor-skipped`）。嵌入图提取：mupdf-rs 无原字节流出口（仅 `image.to_pixmap()`），实现为**重渲染 PNG**——同版本渲染确定性成立；跨平台字节一致由发布自举烟测实证，若漂移则 golden 书去图并降级为行为测试盖（预案）。
- **链接**：URI annotation 原样保留 `<a href>`；GoTo 目标尽力解析为书内锚点（目标页 + y → 所在章的标题 slug），失败降级纯文本。
- **乱码防线**：U+FFFD 与私用区字形在提取层即剔除（控制字符原就丢弃；2026-11-01 从"占比 > 5% 告警"改**剔除制**，码仍 `pdf-garbled-text`——同根因：源缺 ToUnicode，读者本会见到豆腐块），剔除量汇总一条 warning；剔除后可提取字符归 0 的纯乱码书落扫描版致命轨。
- **扫描版拒绝**：噪音剔除后正文可提取字符数为 0 → `BuildError` 致命轨"疑似扫描版需 OCR"，不静默出空书（页眉/页脚也算字符，故判定必须在噪音剔除之后）。
- **确定性**：同一 PDF 字节 → 同一 EPUB 字节。全部判定在固定序结构上（BTreeMap / 排序向量），浮点比较一律 `total_cmp` + 固定阈值；golden 书不设重渲染区域（位图路径由行为测试盖，规避跨平台光栅化字节差进 golden）。
- **WarningCode 扩码（6，只增不改）**：`pdf-garbled-text`（2026-11-01 语义细化为剔除制，码名不变）/ `pdf-table-skipped` / `pdf-vector-rasterized` / `pdf-noise-stripped` / `pdf-link-degraded` / `pdf-decor-skipped`（非内容图形/图片剔除汇总——装饰区域、实心文字框、边框壳、被完全包含的稀疏重叠区域、近全浅色图像块、微型与条带位图；2026-11-01/11-02 语义两度扩展，码名不变）；扫描版拒绝走致命轨不是 warning。每个启发式至少一条测试；fixture PDF 语料入库 `fixtures/pdf/`（生成脚本 `scripts/gen-pdf-fixtures.py`，reportlab invariant 模式）。
- **义务清单执行差异**：干净 HTML 天然成立（重排产物）；heading id 走 slug 去重同算法；单页提取失败 → warning 跳过该页继续（义务 5）。

### epub 前端（2026-11-13 评估定稿；2026-11-19 实施定稿）

输入侧第五前端：EPUB → BookDraft **重整路线**——"半成品 EPUB 进、干净 EPUB3 出"，pass 链与 writer 零改动复用。本节 2026-11-19 实施时定稿；后续偏差须先改本节再动代码。

- **范围（拍板 2026-11-13）**：第一档只吃 reflowable（EPUB3 为主，兼容读 EPUB2）；fixed-layout / media-overlays / scripted / 远程资源为非目标；截图降级不进第一档——"重整"对 fixed-layout 无从谈起，语义上属另一产品。
- **清洗（拍板 2026-11-13，清单 2026-11-19 落地；2026-12-23 实书取证补三口径）**：全丢口径——源内嵌 `<style>`、排版属性、字体全部弃用，统一 base.css 主题 + TransEpub 字体管线（**产物即排版权威**）；语义白名单（epub:type 类信号保、排版类丢）留作后续演进，不进第一档。实施清单：只取内容文档 `<body>` 子节点进章 HTML（head 整体不进）；逐元素剥 `style` 属性、`on*` 事件属性、`epub:type`；**属性改白名单（2026-12-23）**——只留语义/结构/合法排版属性（`id` `class` `href` `src` `alt` `title` `lang` `dir` `role` `colspan` `rowspan` `headers` `scope` `start` `reversed` `value` `open` `datetime` `cite` `aria-*`；`type` 仅 `ol`/`li`；`width`/`height` 仅 `img`/`svg`/`image` 且值必须纯整数；svg 的 `viewBox`/`preserveAspectRatio`/`version`），其余外来/排版属性（Calibre 自定义属性如 `zy-footnote`、`align`/`valign`、百分比 `width` 等）一律剥除（全丢口径的落地形态，外源属性直传是 epubcheck RSC-005 主源）；**呈现元素展开（2026-12-23）**——`center`/`font`/`big`/`tt`/`strike` 去标签留子节点（HTML5 内容模型不允许）；**章内 id 唯一（2026-12-23）**——重复 id 保留首次出现、后续重复者剥除 `id`（源侧脏数据直传会触发 epubcheck RSC-005 Duplicate ID）；**XHTML 自闭合归一（2026-12-24 二轮取证）**——html5ever HTML 模式忽略非 void HTML 元素的自闭合斜杠（`<a id="x"/>` 被当开标签吞掉后续正文，O'Reilly EPUB2 实证 178 条 RSC-005）：解析前预归一，非 void 元素的 `<tag .../>` 改写为 `<tag ...></tag>`（注释/CDATA/raw text 元素内容不参与）；**未知元素展开（2026-12-24）**——HTML 命名空间下的非 HTML5 标准元素（源侧脏标签如 `<step_id>`）去标签留子节点，svg/mathml 外来命名空间子树原样保留；script/style/noscript/template 由 dom.rs 序列化单点丢弃（既有规则，不另做一遍）；CSS/字体条目**不登记资产**（全丢）。
- **解析（拍板 2026-11-13，分工 2026-11-19 定稿）**：XHTML 经 html5ever 容错解析直进 `Chapter.html`，**不设 md 中间态**——html→md 往返是有损转换（复杂表格/脚注语义/SVG 降级），且最终 HTML 受 comrak 方言表达力上限约束，对"编程文档保真"净损失；web 前端"HTML 直进 IR"为既有先例。**结构 XML 与内容 XHTML 分工**：container.xml / OPF package / ncx / encryption.xml 走 `quick-xml`（纯 Rust、musl 兼容；html5ever 是 HTML 解析器，XML 自闭合 `<item/>` 的斜杠会被吞掉致 manifest/spine 嵌套错乱，不可用于包文档）；nav.xhtml 是 XHTML，与内容文档同走 html5ever。SVG/MathML 在容错解析下的存活属实施时实测项。
- **编址（2026-11-19 定稿）**：`Chapter.source` 与资产键统一使用 **zip 内部路径**编址空间（`Text/ch1.xhtml`、`Images/a.png` 等，经 RelPath 校验）——章节间相对引用以章节 source 所在目录为基解析（refs.rs `resolve_rel` 共用），link-rewrite Path 世界语义零改动解析跨章引用与锚点。**实测补一处（2026-11-19，"跨章锚点是否需扩展"的实测答案）**：SVG 包裹图像 `<image href>` 不在 link-rewrite 既有 `img[src]`/`source[src]` 面内，已扩——命中资产照常改写 href；缺失降级为**剥 href**（`<image>` 无 href 合法；文本占位在 svg 内不合法，与 img 分轨）。**实书取证修正（2026-12-23）**：`<image xlink:href>`（带 `xlink` 前缀）在属性选择器 `image[href]` 下不命中（scraper 属性选择器按命名空间匹配——4 本外源书的 SVG 封面图引用全部漏改写，href 停留在源包内路径 → epubcheck RSC-007）；选择面改按**标签** `image`，属性读取/改写按 local name（`href` 与 `xlink:href` local 同为 `href`，`get_attr`/`set_attr` 按 local 命中、前缀原样保留）。
- **输入安全（zip 面首次由自有代码承接；数值 2026-11-19 定稿）**：zip crate（纯 Rust、musl 兼容）+ 准入/兜底双层——事前 central directory 校验（条目名过 RelPath 校验防穿越、条目数 ≤ 4096、声明解压总量 ≤ 256 MiB）+ 事中流式解压累计限额（同额度实时累计；central directory 是不可信声明，两层缺一不可）；任一超限 → 致命轨。**重复条目名不设防**（2026-11-19 实测：zip 7.x central directory 以名字为键 IndexMap，解析即去重，名字混淆面已被 crate 消化）。**数值 2026-12-24 实测定标**：`D:\Book` 全量 221 本 EPUB 实测条目数最大 695（中位 132）、声明解压总量最大 51.6 MiB（中位 9.0）、单条目最大 6.1 MiB；4096 条目余量 5.9×、256 MiB 余量 5.0×，现行数值维持不变；zip-slip / 压缩炸弹 / 畸形容器入毒夹具语料（仓库无常设 fuzz 目录，毒夹具即常设语料形态）。
- **probe / load（2026-11-19 细化）**：Vfs 内恰好一个 `.epub` + container.xml 实证双判据（不得见 zip 即认）。probe 判定细则：zip 容器整体不可读（畸形/配额违例）→ 仍 Matched + StructureAmbiguous 预览降级（`.epub` 扩展是强信号，具体死因由 load 致命轨给出——pdf 前端"打不开仍认"同款，诊断体验优先）；container.xml 条目缺失（zip 可读）→ 不是 EPUB，NoMatch；条目在但解析失败 → Matched + 降级预览。spine 顺序即书序（`linear="no"` 条目跳过 + 汇总 warning——非正文流语义）；nav（EPUB3）/ ncx（EPUB2）双 toc 解析；章题链 = toc 条目 > 章 XHTML 首个 h1 > 文件名 stem；dc:* 元数据走既有"源内优先"契约（dc:title/creator/language/description 非空优先、配置兜底）；封面 = manifest `properties` 含 cover-image（EPUB3）或 `<meta name="cover">`（EPUB2）。
- **失败双轨（2026-11-19 细化 DRM 判据）**：DRM = **spine 内容文档被加密**（encryption.xml 的 EncryptedData 覆盖任一 spine 条目，且算法非字体混淆）→ 致命轨（同扫描版 PDF 口径，不解不试）；仅字体混淆条目（IDPF/Adobe font algo）→ 该资产不登记继续（全丢口径本就弃用源字体）；其余加密非内容资源 → `AssetData::Missing` + warning。spine 空 / container.xml 指向的 OPF 缺失 → 致命轨；**manifest 声明了但 zip 无字节**的资源 → `AssetData::Missing` + warning（与结构缺失分轨）；单章解析失败 → warning 跳过（义务 5）。
- **WarningCode 扩码（2026-11-19，只增不改语义）**：`epub-chapter-skipped`（单章解析失败跳过汇总）/ `epub-asset-missing`（manifest 声明但 zip 无字节或被加密的资源）/ `epub-linear-skipped`（linear="no" 条目跳过汇总）。容器与配额违例、DRM、结构缺失走致命轨不是 warning。
- **验收依据**：毒夹具（合法 EPUB2/3、脏 CSS、ncx-only、DRM、畸形 zip、SVG 包裹图像、炸弹负例）+ golden 第 7 本 + epubcheck 门；实书取证修复轮照 pdf 轮方法论（真实 EPUB 脏度必超夹具预期）。

## IR 枢轴：BookDraft

IR 是 frontends 的终点、pipeline 的起点，也是整个架构的中心契约。

```rust
pub struct BookDraft {
    pub meta: BookMeta,
    pub toc: Vec<TocItem>,                   // 嵌套目录，引用 ChapterId
    pub chapters: Vec<Chapter>,              // 顺序即 spine 顺序
    pub assets: BTreeMap<SourceKey, Asset>,  // 章节外资源（图片/字体/封面）
    pub warnings: Vec<Warning>,              // 全程累积，只增不减
}

pub struct Chapter {
    pub id: ChapterId,
    pub title: String,
    pub source: SourceKey,   // 来源标识：诊断定位 + 相对引用的解析基址
    pub html: String,        // 干净 HTML，保留原始 href/src
}

pub struct ChapterId(pub u32);   // = chapters 下标 = spine 序

pub struct TocItem {
    pub chapter: Option<ChapterId>,  // None = 纯分组标题（mdBook part）
    pub title: String,
    pub children: Vec<TocItem>,      // 嵌套不拍平（mdBook 语义）
}

pub struct Asset {
    pub source: SourceKey,
    pub data: AssetData,
}

pub enum AssetData {
    Owned(Vec<u8>),   // load 时已就绪（本地文件 / data: URI / 封面）
    Remote(Url),      // 由 asset-resolve pass 经 Fetcher 拉取
    Missing,          // resolve 失败的终态；引用方降级处理
}

pub struct BookMeta {
    pub title: String,
    pub authors: Vec<String>,
    pub language: String,          // BCP-47
    pub description: Option<String>,
    pub cover: Option<SourceKey>,  // 指向 assets 里的封面
}
```

### 不变量（违反即 bug）

1. `ChapterId` 恒等于 chapters 下标；`toc` 只引用存在的 ChapterId。
2. **load 之后 pass 不得增删章节、不得改变顺序**——pass 只能改章节内容与资产状态。这是 link-rewrite 依赖的前提（章节身份必须先稳定）。
3. 章节 HTML 中对其他章节/资产的引用，在 link-rewrite 之前必须保持原始形式。
4. `assets` 的键与章节 `source` 同处一个 `SourceKey` 编址空间。
5. `warnings` 单调递增；任何"跳过/降级/剔除"决定都必须伴随一条 warning（可追溯）。

### SourceKey 规范化（链接改写的地基）

```rust
pub enum SourceKey {
    Path(RelPath),  // Vfs 世界：相对源根的规范化路径
    Url(Url),       // Pages 世界：规范化 URL（无 fragment）
}
```

- Path 侧：'/' 分隔、去 `./`、拒绝 `..`；保留原始大小写（大小写折叠由 Vfs 实现负责一致性）。
- Url 侧：绝对化、去 fragment、scheme/host 小写、去默认端口、path 与 query 原样保留。
- **Path 键与 Url 键永不互相解析**——两个世界各管各的；跨世界引用本身就是 `LinkUnresolved`。

## 输出侧

```rust
pub trait Writer: Send + Sync {
    fn format(&self) -> &'static str;   // "epub3"；未来 "pdf" 等在此扩展
    fn write(&self, book: &BookDraft, config: &ResolvedConfig) -> Result<Vec<u8>, BuildError>;
}

/// 由 Converter 组装的最终产物
pub struct BuildOutput {
    pub format: String,
    pub bytes: Vec<u8>,      // EPUB 字节；落盘/上传由壳层决定
    pub report: BuildReport,
}

pub struct BuildReport {
    pub warnings: Vec<Warning>,
    pub stats: BuildStats,   // 章节数 / 资产嵌入数 / 资产缺失数 / 链接改写数 / 未解析链接数…
    pub pass_timings: Vec<PassTiming>,  // per-pass 耗时（2026-11-03 增）
}

pub struct PassTiming {
    pub name: String,  // pass 名，与执行序一致
    pub ms: u64,       // 毫秒（as_millis 截断）
}
```

Writer 返回**字节而非文件路径**是刻意决定：core 不碰文件系统，产物处置权在壳层。

**per-pass 耗时口径**（2026-11-03 增，性能量化地基第一层）：`pass_timings` 按执行序收集 pass 链每个 pass 的耗时（`Instant` 起止相减，毫秒截断）；**只覆盖 pass 链**——probe（前端探测）与 load（前端提取）不在内，write 阶段也不收（writer 组装非 pass）。诊断日志的 `pass <name> <ms>ms` 行与该字段同源同刻（converter 单点），互不绑定的是呈现渠道不是数据来源。`BuildReport` 序列化 `rename_all = "kebab-case"`，字段名落 `"pass-timings"`（warnings/stats 单词名不受影响）。

### EPUB 输出增强三件（2026-10-30 评估定稿；2026-10-31 契约定稿并实施）

对照 Pandoc 默认模板与 EPUB 惯例的差距盘点：基础盘不动（代码保真线已是差异化强项，暗色模式超 Pandoc 默认），补三件，全部落在 writer 层、前端零改动。合法性与词汇以下列 epubcheck 5.2.1（EPUB 3.3 规则）最小探针实证为准：

1. **脚注语义化**（收益最大）：comrak 0.55 脚注输出为引用 `<sup class="footnote-ref"><a href="#fn-N" … data-footnote-ref>` + 章末 `<section class="footnotes" data-footnotes><ol><li id="fn-N">` 体；writer 渲染章节页时做形态转换（`writer/footnotes.rs`，按 comrak 确定性形态做字符串级识别，不引入 HTML 重序列化）：
   - 引用 `<a>` 加 `epub:type="noteref" role="doc-noteref"`；**属性幂等（2026-12-23 实书取证补）**——目标标签已有 `role`（或 `epub:type`）属性时不重复写：epub 前端保留的源 `role="doc-noteref"` 与 writer 补写叠加会产出同标签两个 `role` 属性（XML 非良构，epubcheck FATAL RSC-016 实证）；
   - 每个 `<li id="fn-N">` 变 `<aside class="footnote footnote-item" epub:type="footnote" id="fn-N" role="doc-footnote">`（section/ol 包裹层摘除，aside 平铺章末，id 原样保留——锚点兼容）；
   - 回链 `<a class="footnote-backref">` 加 `epub:type="backlink" role="doc-backlink"`（aria-label 保留；同款属性幂等：已带 `role`/`epub:type` 者不重写）；
   - 章节页 `<html>` 统一加 `xmlns:epub="http://www.idpf.org/2007/ops"`（epub:type 的命名空间前提，无论该章有无脚注）；
   - 形态不匹配（如 web 前端透传的第三方脚注标记）原样通过，不猜不改；识别失败不报错（writer 无容忍轨出口，宁缺勿错）。
   - 解锁 Kobo/iBooks 弹窗脚注；base.css 以 `aside.footnote` 延续原 `.footnotes` 缩排视觉。
2. **landmarks nav + OPF guide**：nav.xhtml 增第二个 nav `epub:type="landmarks"`（`hidden="hidden"`）——条目仅两项：cover（有封面页时）与 bodymatter（首章，"Begin Reading"）；**不放 toc 自引用**（nav 不进 spine，对 `#toc` 的片段引用被 epubcheck RSC-011 实证拒绝）。content.opf 增 EPUB2 legacy `<guide>`（探针实证 3.3 包内合法）：`cover`（有封面页时）/ `toc` / `text`（首章）三类 reference。地标与 guide 的 title 用固定英文串——结构导航由 `epub:type`/`type` 驱动，标签不承担 i18n。
3. **base.css 微补**：`-epub-hyphens` / `hyphens: auto`（`pre`/`code` 显式 `none`——代码块禁断词）；生效前提是文档带语言，writer 同步给章节页与 nav 的 `<html>` 写 `lang` + `xml:lang`（取 `book.meta.language`）；`p { widows: 2; orphans: 2 }`；`table, figure, img { break-inside: avoid; page-break-inside: avoid }`。

每件随实施走 golden 再生（diff 人工确认）+ epubcheck 门；真机弹窗表现记 manual-checklist。

## 错误模型：双轨

```rust
pub enum BuildError {
    Cancelled,                                // 协作式取消触发
    Source(String),                           // 源不可读 / 无前端可识别
    Fatal { code: &'static str, message: String }, // 不可恢复错误
}

pub struct Warning {
    pub code: WarningCode,
    pub source: Option<SourceKey>,   // 定位到章/页/资产
    pub message: String,
}

pub enum WarningCode {
    AssetFetchFailed, AssetTooLarge, AssetUnsupported,
    LinkUnresolved, PageExtractFailed, DirectiveUnresolved,
    StructureAmbiguous, EncodingLossy, DuplicateSource,
    HighlightSkipped,   // 代码语言/主题名无法解析（MVP1 补充）
    FontFallback,       // 字体管线降级（2026-10-30 增：下载/校验/子集/改名失败
                        // 回落 preset 或跳过内嵌——fuzz 曾在其相邻路径抓 panic）
    // … 只增不改语义
}
```

- **致命轨**：`Result::Err` 中止整次转换（取消、源不可读、写出失败）。
- **容忍轨**：warning 进 `BookDraft.warnings`，最终进 BuildReport——机器可读（code + 定位），服务与 `--strict` 模式据此决策。
- core 的输入处理路径**禁止 panic**；壳层（服务）可另加 `catch_unwind` 保险，但那不是 core 的契约。

### 故障上报：三接收点统一（2026-10-30 增，同日实施落地）

出口形态（CLI / GUI / 未来服务）可以不同，**接收点唯一**——共三处，全部落在既有契约上，不新建平行故障体系：

1. **实时**：`ProgressSink::warning`（见下节，默认空实现）——容忍轨构建中逐条镜像推送。
2. **结局**：`BuildReport.warnings`——容忍轨权威汇总；实时通道只是它的视图。
3. **致命**：`Result<BuildOutput, BuildError>` 返回值。致命故障**不走** warning 通道：出口必须处理它，不存在漏看；warning 可忽略，所以才配专门通道。

三路数据同源：core 内部收敛到一个 **Reporter**（收集 `BookDraft.warnings` + 同时刻镜像推 `ProgressSink::warning`）单点出口，各组件不直接操作 warnings vec——两路永不分叉。组件失败点随此扩码补齐 `WarningCode`（只增不改语义；已知缺口如 ttf 解析失败的降级路径——fuzz 曾在其相邻路径抓到 panic，此类"能降级的失败"应报 warning 退默认形态而非中止）。

实施口径（2026-10-30 落地）：Reporter 与自由函数形都在 `trans-epub-core::reporter`；pass 侧经 `PassCtx.reporter` 上报（执行器持有中转批次，pass 边界并入权威 vec，顺序与执行序一致）；前端 load 期在**入账合并点**走 Reporter——不在 detect/prepare 内部镜像，因为 convert 先 probe 后 load，同一批 warning 会在两条路径各记一次，镜像埋在记录点会重复推事件（probe 侧同批 warning 走 Outline 呈现，本来就不该镜像）；pass 侧记录点即镜像点（asset-resolve / link-rewrite / highlight / fonts 全部改道）。字体六处失败点从误用的 `structure-ambiguous` 扩码为 `font-fallback`。两路一致性由 behavior 层（Reporter 对账：镜像事件序 == report.warnings）与 CLI e2e（stderr 实时行码多重集 == `--report json` warnings）双向钉死。

**出口适配是壳层的事**（core 不碰 stderr / UI / 网络，同 Writer 只回字节的分界）：CLI 做实时 stderr 行 + 结尾汇总表 + 退出码映射；GUI 把回调投递到 UI 线程再呈现（core 在工作线程跑），`Warning.source`（SourceKey）供点击定位到章/页；服务可选流式（SSE / JSON 行）透传实时事件，report 本就 Serialize 可直接作 API 响应字段、致命轨映射 HTTP 状态码。未来新形态（TUI / WASM 前端等）实现同一个 `ProgressSink`、读同一份 report、处理同一个 `Err`，core 零改动。

## 进度与取消

```rust
pub trait ProgressSink: Send + Sync {
    fn stage(&self, name: &str);                        // 阶段切换：probe/load/各 pass 名/write
    fn item(&self, done: u64, total: u64, note: &str);   // 细粒度心跳（按章/按页）
    fn warning(&self, w: &Warning) {}                    // 容忍轨实时镜像；默认空实现对现有实现零破坏
    fn is_cancelled(&self) -> bool { false }             // 取消检查点
}
```

- `stage` 用字符串而非枚举：**自定义 pass 也要能报进度**，不因扩展改契约类型（开闭原则的细节体现）。
- `warning`（2026-10-30 增）是容忍轨的实时镜像：pipeline 记 warning 的同一时刻推给壳层，供 CLI/GUI 实时呈现；权威汇总仍只有 BuildReport 一份（见"故障上报：三接收点统一"）。默认空实现——不关心实时的调用方（含既有实现与测试 mock）一行不改。
- 取消是协作式的：pipeline 在 pass 边界与每章边界检查 `is_cancelled`，命中即返回 `BuildError::Cancelled`。core 自己不建线程、不起运行时。

## 配置模型

```rust
/// 已合并的最终配置。合并优先级（TOML < front matter < CLI flags）是壳层的责任，
/// core 不感知配置从哪来。
pub struct ResolvedConfig {
    pub book: BookMetaCfg,        // 元数据兜底值：标题/作者/语言/封面路径
    pub structure: StructureCfg,  // 探测规则开关、显式章节声明（声明 > 探测）、include/exclude
    pub markdown: MarkdownCfg,    // 方言开关（默认 GFM + front matter + 脚注 + 任务列表 + admonition）
    pub mdbook: MdbookCfg,        // 指令展开选项
    pub web: WebCfg,              // 正文抽取：预设名 / 选择器覆盖 / 清理规则
    pub assets: AssetsCfg,        // remote: bool、单文件大小上限、总大小上限
    pub highlight: HighlightCfg,  // 亮/暗主题、未知语言回退
    pub wrap: WrapCfg,            // PreWrap（默认）| Hard { width: 92 }
    pub theme: ThemeCfg,          // 内置主题 + extra_css: String（壳层已把文件读成字符串）
    pub fonts: FontsCfg,          // 内嵌字体（见下）
}
```

各字段的默认值以需求定稿 v1.0 为准。原则：**配置只描述"要什么"，不描述"怎么做"**——不存在"跳过某个 pass"这类过程性开关，扩展行为通过 Converter 的装配点完成。

### 内嵌字体（FontsCfg，2026-10-26 增）

```rust
pub struct FontsCfg {
    pub embed: bool,               // 默认 false：产物保持轻量，CJK 书可开
    pub subset: FontSubsetMode,    // Preset（默认，内置 8105 字预子集）| Exact（按书内字符精确子集）
    pub source: FontSource,        // Builtin（默认，Maple Mono CN 子集）| User { data, family }
}
```

- **三正交**：内嵌 on/off × 子集模式 preset/exact × 字体源 builtin/用户路径。用户路径由壳层读成字节进配置（同 `ThemeCfg.extra_css` 先例——core 不做文件 IO 决策）；`family` 缺省时 core 读 name 表得出。
- **builtin 资产**：`crates/trans-epub-core/assets/fonts/TransEpubMono-Regular.subset.ttf`（Maple Mono CN v7.9 子集 + 改名 "TransEpub Mono"，OFL-1.1；溯源与再生成见同目录 NOTICE.md 与 `scripts/gen-font-subset.py`）。**exact × builtin 需要全量字体**：经 Fetcher 下载钉版 URL（release v7.9、sha256 校验），壳层缓存于本地缓存目录；下载/校验失败回落 preset 子集 + warning，不断书。
- **OFL-1.1 义务随书**：内嵌时 writer 在书末加字体许可页（OFL 全文 + 上游版权 + 修改声明（子集 + 改名）+ 溯源 URL），manifest 登记；用户字体不走该页，许可责任在配置方（CLI 对此提示）。
- **off 档**：不嵌任何字体，CSS 代码字体链退回具体名字体链（20-core.md / 50-writer.md 口径）。
- **矛盾配置**：`source = User` 且 `embed = false` 时行为以 embed 为准（不内嵌），CLI 层给出提示（服务侧由前端提示）。

## 稳定性与变更流程

- 契约 crate 的全部 pub 项就是 semver 契约面。
- 破坏性变更流程：先改本文档 → 同步更新受影响的组件文档与 golden → 代码实现 → 版本号 minor 递增。禁止"代码先行、文档追认"。
- IR 字段演进**只加不改**：新增字段带默认值，不重命名、不改已有字段语义。
- Outline / BuildReport 是面向最终用户的展示数据（GUI、服务、dry-run 都直接消费），稳定性要求最高。
