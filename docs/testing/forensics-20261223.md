---
type: testing
status: active
summary: "epub 前端实书取证轮（2026-12-23）：8 本外源原生 EPUB → 四类缺陷契约先行修复 → epubcheck 全绿、归档 tools 可复跑且字节确定"
tags: [trans-epub, testing, forensics, epub]
created: 2026-12-23
updated: 2026-12-24
related: ["manual-checklist.md", "../architecture/30-frontends.md", "../architecture/10-contracts.md"]
authoring_mode: ai_generated
---

# epub 前端实书取证轮（外源样本书 8 本，2026-12-23）

> 取证现场与可复跑工具保存在本地 `tmp/epub-forensics-20261223/`（不进版本库，结构与复跑口径见该目录 `REPORT.md`）。本篇只留结论与指针，坑与教训沉 cairn。

## 样本与方法

- 来源：`D:\Book\编程` 下 29 本原生 EPUB，按 sha256 去重（1 组真重），选 8 本代表覆盖 OPF 2.0（5 本）/ 3.0（3 本）× nav/ncx × 中英 × 大小（最大 28.56MB / 491 spine / 236 项 TOC）。**更正（2026-12-24）**：首轮扫描表把 04/05/06 三本标成 OPF 1.0 有误，复核原始 `package@version` 实为 04/05 = 2.0、06 = 3.0；语料中无 OPF 1.0 书。
- 方法：`trans-epub epub` 走第五前端 probe→load→writer，epubcheck 5.2.1 验收，`fidelity.py`/`residue.py` 核对文本结构保真与清洗残留。

## 发现并修复的四类缺陷（契约先行）

| # | 缺陷 | 修复点 | 证据 |
|---|---|---|---|
| 1 | 脚注语义化与源 `role` 叠加 → 同一标签双 `role`，XML 非良构（FATAL RSC-016） | `writer/footnotes.rs` noteref/backref 补属性幂等 | 06 书 3 章 |
| 2 | 封面类图片 href 用源包内路径而非新章节相对路径（RSC-007） | `pipeline/link_rewrite.rs` `image` 标签按标签选属性（xlink 前缀保留） | 01/02/03/04 |
| 3 | 清洗漏网：自定义属性、`width="50%"`、非图像元素 `width`、呈现元素/`align`（RSC-005） | `frontends/epub/clean.rs` 属性白名单 + 呈现元素展开 | 01/03/04/05 |
| 4 | 注入 nav 锚点 id 与章内已有 id 重复（RSC-005 ×36） | `clean.rs` 章内 id 去重（保首次） | 07 |

契约口径已先行写入 [10-contracts.md](../architecture/10-contracts.md)「epub 前端·清洗/编址/脚注语义化」与 [30-frontends.md](../architecture/30-frontends.md)。

## 验收结果

- 8 本全部 exit 0；**epubcheck 8/8 全 `0 fatals / 0 errors / 0 warnings / 0 infos`**。
- 保真：文本字符比 0.999–1.008；spine 产出恒 +1（生成书名/封面页）；TOC 守恒；assets-missing 全 0；`links-unresolved` 仅 03 = 66（源 ncx 断锚，非缺陷）。
- 门禁：fmt / clippy `-D warnings` / 365 测试全绿（+6 新测），golden 六本字节零变化，docs 三脚本绿。
- 真机抽验（Koodo 2.4.6 CDP，isodesk 隔离桌面会话）：8 本封面/正文/标题/图片渲染正常；目录抽屉三级嵌套展开与真实点击跳转、代码块页可视化均通过；台账见 [manual-checklist.md](manual-checklist.md)。
- 归档可复跑复核：清空 `out/` 后按归档 tools 重建，8 本 epubcheck 全绿且产物 sha256 与归档前逐字节一致（确定性）。

## 二轮：配额实测定标与 EPUB2 变体谱系（2026-12-24）

- **配额实测定标**（只读扫描 `D:\Book` 全部 221 本 EPUB）：条目数最大 695（p95 378 / 中位 132）、声明解压总量最大 51.6 MiB（p95 45.6 / 中位 9.0）、单条目最大 6.1 MiB；现行 4096 条目余量 5.9×、256 MiB 余量 5.0× → 数值维持不变，口径已落入 [10-contracts.md](../architecture/10-contracts.md)「输入安全」。
- **EPUB2 变体谱系**（15 本 OPF2.0）：全部 ncx-only（无 nav），`spine@toc` idref 有 `ncx` / `toc.ncx` / `ncxtoc` 变体；navPoint 19–571 项、嵌套深度 1–5；guide 常见 `cover` / `text` / `toc`；无 `linear="no"`、无 page-progression、无缺失 manifest idref。EPUB3 中 10 本 nav+ncx、1 本 ncx-only（无 nav 走 ncx 兜底成功）。
- **变体/极值 17 本复验**（15 本 OPF2 + 1 本 EPUB3 ncx-only + 1 本 51.6 MiB 极值书）：全部 exit 0，**epubcheck 17/17 全 0/0/0/0**。修两处 + 一处顺手：
  1. XHTML 自闭合标签被 html5ever 当开标签（O'Reilly EPUB2 `<a id=".."/>` 索引锚吞掉后续正文 → 178 条 RSC-005）：clean 解析前预归一，非 void 元素 `<tag .../>` → `<tag ...></tag>`；
  2. 源侧脏标签 `<step_id>` 直传 RSC-005（RAG-Ready 模板代码文本）：HTML 命名空间下非 HTML5 元素去标签留子节点（svg/mathml 子树保留）；
  3. 裸 `href="#"` 空锚点不再报 `link-unresolved`（i-VISTA 20 条噪音消除）。
- 源侧非缺陷保持 warning：v13 `#pfd` 目标在下一章、v12 66 条源 ncx 断锚、v10 `/doc-aposd/...` 站内根路径残留、v15 manifest 声明的 89 张图 zip 无字节、v07 `Images/ch10.html#recovering_from_errors` 脏链。
- 同轮 CI 排障：ci.yml proxy-immunity job env 大小写重键致 workflow 不启动（已删小写重键 + env 下放测试步）；golden epub 封面 1x1 PNG 改 48×64 过 mutool 非空白冒烟（golden 已再生）。

## 未决与后续

- 03 的 66 条 link-unresolved 属源侧断锚，保持 warning 降级，不做补锚。
- 05 的源 spine 仅 2 章（ncx 236 项）系源书结构烂，产物 TOC 守恒即可。
- 已清欠（2026-12-24）：zip 准入配额实测定标、EPUB2 变体谱系深挖见上节；后续候选：本轮变体修复按需真机复验。
- 一轮取证现场与可复跑工具仍留本地 `tmp/epub-forensics-20261223/`；二轮扫描/变体复跑过程在本地 `tmp/deferred-calibration/`（均不进版本库）。
+++