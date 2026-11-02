//! pdf 前端：非扫描版 PDF → EPUB 重排（第四前端，2026-10-31）。
//! 引擎 `mupdf`（default-features=false，自包含 C 构建，AGPL 同源）。
//! 管线与阈值口径 10-contracts.md「pdf 前端」、30-frontends.md「pdf 前端」。
//! 子模块：extract（引擎→中间模型）/ restore（文字复原）/ noise（页眉页脚
//! 剔除）/ structure（XY-cut + 聚类）/ graphics（图形区域差分）。

mod extract;
mod graphics;
mod noise;
mod restore;
mod structure;

// 内部热点函数与输入类型放宽给 benches/ 微基准（#[doc(hidden)]，非承诺
// API）；子模块本身保持私有，只 re-export 这一扇面。
#[doc(hidden)]
pub use graphics::{Region, RegionKind, filter_decor};
#[doc(hidden)]
pub use structure::{DocStats, Item, PageSlice, order_slice};

use comrak::Anchorizer;
use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::error::{BuildError, Warning, WarningCode};
use trans_epub_contract::frontend::{DiagSink, Frontend, LoadEnv, Outline, OutlineItem, Probe};
use trans_epub_contract::ir::SourceKey;
use trans_epub_contract::ir::{Asset, AssetData, BookDraft, TocItem};
use trans_epub_contract::source::{RelPath, Source, Vfs};

use crate::reporter;

// —— 中间模型（页 → 行 → 字符；链接/图为页附属） ——
// RawChar/RawLine 及下方 re-export 的内部热点函数以 #[doc(hidden)] pub
// 放宽，仅供 benches/ 微基准构造输入，非承诺 API（organization.md 纪律）。

#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub struct RawChar {
    pub ch: char,
    /// 字形原点 x。
    pub x: f32,
    /// 推进宽度。
    pub w: f32,
    pub size: f32,
    /// 等宽字体（剥子集前缀后按名判定）。
    pub mono: bool,
    /// 粗体（`Font::is_bold` ∨ 字体名含 bold/heavy/black）——标题层信号，
    /// 机翻重排书标题字号与正文拉平后仅存的层级线索。
    pub bold: bool,
    /// 链接（全局编号，展平后指向 all_links）。
    pub link: Option<u32>,
}

/// 视觉行（mupdf line 粒度），`y` 为首字符基线。
#[derive(Debug)]
#[doc(hidden)]
pub struct RawLine {
    pub y: f32,
    pub chars: Vec<RawChar>,
}

#[derive(Debug)]
pub(crate) struct RawImage {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    /// PNG 字节（嵌入图重渲染 / 区域截图）。
    pub data: Vec<u8>,
    /// 墨迹核心 rect（区域截图 = 直线 run 骨架夹进 rect；嵌入图 = 自身 rect）
    /// ——正文剔除按它判（10-contracts「区域与正文互斥」墨迹核心防线）。
    pub core: (f32, f32, f32, f32),
    /// true = graphics 发现的表格/矢量区域（渲染差分时按图掩掉）。
    pub region: bool,
}

#[derive(Debug)]
pub(crate) struct RawPage {
    pub width: f32,
    pub height: f32,
    pub lines: Vec<RawLine>,
    /// 被噪音剔除的行（页眉/页脚/页码/运行页眉）：不再进正文流与切片，但
    /// 保留供区域检测的差分掩膜用——剔而不露，否则页脚墨迹与水印碎片在
    /// 差分网格里合并成更高组件被截成图（Go 实测 +11 张碎图）。
    pub noise: Vec<RawLine>,
    pub images: Vec<RawImage>,
    pub links: Vec<PageLink>,
}

#[derive(Debug)]
pub(crate) struct PageLink {
    pub rect: (f32, f32, f32, f32),
    pub kind: LinkKind,
}

#[derive(Debug)]
pub(crate) enum LinkKind {
    /// URI annotation（外链原样保留）。
    Uri(String),
    /// 内部跳转；`y` 仅 XYZ/FitH 目标携带（None = 页首）。
    Goto { page: u32, y: Option<f32> },
}

/// Vfs 内恰好一个 `.pdf` 才命中（0 或 ≥2 → 不认）。
pub struct PdfFrontend;

impl Frontend for PdfFrontend {
    fn name(&self) -> &'static str {
        "pdf"
    }

    fn probe(&self, source: &Source, _config: &ResolvedConfig) -> Probe {
        let Some((rel, bytes)) = find_pdf(source) else {
            return Probe::NoMatch;
        };
        let key = SourceKey::Path(rel.clone());
        // outline 书签树预览（不解析页面内容）；失败降级单项并收 warning。
        // load 侧同一信息静默降级——convert 先 probe 后 load，镜像会推两次。
        let (items, warnings) = match open_doc(&bytes) {
            Ok(doc) => match doc.outlines() {
                Ok(ols) if !ols.is_empty() => (outline_tree(&ols, &key), vec![]),
                _ => (single_item(&rel, &key), vec![]),
            },
            Err(e) => (
                single_item(&rel, &key),
                vec![Warning::new(
                    WarningCode::StructureAmbiguous,
                    Some(key),
                    format!("pdf 打开失败（probe 预览降级）: {e}"),
                )],
            ),
        };
        Probe::Matched {
            outline: Outline {
                kind: "pdf",
                items,
                warnings,
            },
        }
    }

    fn load(&self, source: &Source, env: &LoadEnv<'_>) -> Result<BookDraft, BuildError> {
        let Some((rel, bytes)) = find_pdf(source) else {
            return Err(BuildError::Source(
                "pdf frontend requires exactly one .pdf file".into(),
            ));
        };
        let doc = open_doc(&bytes)?;
        let (mut pages, failed, garbled, extract_diag) = extract::pages(&doc)?;
        if let Some(d) = env.diag.as_ref() {
            for line in &extract_diag {
                d(line);
            }
        }

        let mut book = BookDraft::default();
        let mut warns = Vec::new();
        let mut rep = reporter::Reporter::new(&mut warns, env.progress);
        let key = SourceKey::Path(rel.clone());
        let stem = stem_of(&rel);

        // 单页失败 → warning 跳页继续；全失败 → 致命（义务 5）
        report_failed_pages(&failed, &doc, &key, &mut rep)?;
        // 链接展平为全局编号（跨页段落拼接后仍可解析）
        let all_links = flatten_links(&mut pages);
        // 噪音剔除（章界桶口径）→ 扫描版拒绝 → 乱码计数告警（乱码字形在
        // 提取层已剔除；判定顺序即口径：扫描版判定必须在噪音剔除之后）
        let chapter_starts = chapter_start_pages(&doc, &pages);
        sanitize_pages(
            &mut pages,
            &key,
            garbled,
            &chapter_starts,
            &mut rep,
            env.diag.as_ref(),
        )?;

        let stats = structure::doc_stats(&pages);
        let heads = structure::HeadLevels::collect(&pages, &stats);
        if let Some(d) = env.diag.as_ref() {
            d(&format!(
                "pdf heading-tiers body={:.1} {}",
                stats.body_size,
                heads.describe()
            ));
        }

        // 图形区域（表格/矢量）→ 截图追加进 images（差分时按图掩掉）；
        // 返回装饰剔除量，与嵌入小图剔除合并汇总
        let decor_skipped = detect_regions(&doc, &mut pages, &key, &mut rep, env.diag.as_ref());
        // 嵌入位图高度过滤必须在 detect_regions **之后**：先删会让 diff_grid
        // 失去掩膜对象、小图像素反被当成矢量区域截图（junk 夹具实测踩坑）
        let small_imgs = filter_small_images(&mut pages);
        let dropped = decor_skipped + small_imgs;
        if dropped > 0 {
            rep.report(Warning::new(
                WarningCode::PdfDecorSkipped,
                Some(key.clone()),
                format!(
                    "{dropped} 处非内容图形剔除（装饰区域/实心文字框/微型与条带位图），文字照常提取"
                ),
            ));
        }

        // 图片资产：`{dir}{stem}.assets/img-{page:03}-{seq:03}.img`
        //（.img 后缀交 writer 单点魔数嗅探定 mime/输出扩展名）
        let (assets, img_srcs) = build_assets(&pages, &rel)?;

        // 章节范围 + toc（一次遍历：无目标书签 → 分组节点 + StructureAmbiguous）
        let (ranges, toc) = build_ranges_and_toc(&doc, &pages, &stem, &key, &mut rep);

        // 章切片 → 语义流 → HTML
        let chapter_slices = assign_slices(&pages, &ranges, env.diag.as_ref());
        let mut head_pos: Vec<HeadPos> = Vec::new();
        let mut emitted: Vec<(String, String)> = Vec::new();
        let mut degraded = 0usize;
        for (ci, slices) in chapter_slices.iter().enumerate() {
            let html = chapter_html(
                slices,
                ci,
                &stats,
                &heads,
                &img_srcs,
                &all_links,
                &mut head_pos,
                &mut degraded,
                env.diag.as_ref(),
            );
            emitted.push((ranges[ci].title.clone(), html));
        }
        if degraded > 0 {
            rep.report(Warning::new(
                WarningCode::PdfLinkDegraded,
                Some(key.clone()),
                format!("{degraded} 处内部链接未能解析为书内锚点，已降级纯文本"),
            ));
        }
        book.warnings = warns;
        book.assets = assets;
        for (title, html) in emitted {
            book.push_chapter(title, key.clone(), html);
        }

        fill_meta(&mut book, &doc, &stem, env.config);
        book.toc = toc;
        Ok(book)
    }
}

// —— load 阶段 helper（编排单步；阈值与顺序口径 10-contracts.md「pdf 前端」）——

/// 单页提取失败 → warning 跳页继续；全失败 → 致命（义务 5）。
fn report_failed_pages(
    failed: &[u32],
    doc: &mupdf::Document,
    key: &SourceKey,
    rep: &mut reporter::Reporter<'_>,
) -> Result<(), BuildError> {
    for p in failed {
        rep.report(Warning::new(
            WarningCode::PageExtractFailed,
            Some(key.clone()),
            format!("pdf 第 {} 页提取失败，已跳过", p + 1),
        ));
    }
    if doc.page_count().unwrap_or(0) > 0 && failed.len() as i32 == doc.page_count().unwrap_or(0) {
        return Err(BuildError::Source("pdf 页面提取全部失败".into()));
    }
    Ok(())
}

/// 各页链接重编为全局连续编号（跨页段落拼接后仍可解析）。
fn flatten_links(pages: &mut [RawPage]) -> Vec<PageLink> {
    let mut all_links: Vec<PageLink> = Vec::new();
    for page in pages {
        let offset = all_links.len() as u32;
        for line in &mut page.lines {
            for c in &mut line.chars {
                if let Some(l) = c.link {
                    c.link = Some(offset + l);
                }
            }
        }
        all_links.append(&mut page.links);
    }
    all_links
}

/// 顶层书签 → 章起点页（升序去重）——噪音剔除的章界桶界。无书签或书签
/// 解析失败 → 空表（全书一桶，行为与无桶口径一致）。
fn chapter_start_pages(doc: &mupdf::Document, pages: &[RawPage]) -> Vec<u32> {
    let mut starts: Vec<u32> = doc
        .outlines()
        .unwrap_or_default()
        .iter()
        .filter_map(|o| outline_target(o, pages).map(|(p, _)| p))
        .collect();
    starts.sort_unstable();
    starts.dedup();
    starts
}

/// 噪音剔除（页眉/页脚/页码）→ 扫描版拒绝 → 乱码计数告警。
/// 顺序即口径：扫描版判定必须在噪音剔除之后（页眉也算字符）；
/// 乱码字形在提取层已剔除（10-contracts「乱码防线」剔除制），这里只汇总。
fn sanitize_pages(
    pages: &mut [RawPage],
    key: &SourceKey,
    garbled: u32,
    chapter_starts: &[u32],
    rep: &mut reporter::Reporter<'_>,
    diag: Option<&DiagSink>,
) -> Result<(), BuildError> {
    let stripped = noise::strip(pages, chapter_starts, diag);
    if stripped > 0 {
        rep.report(Warning::new(
            WarningCode::PdfNoiseStripped,
            Some(key.clone()),
            format!("剔除 {stripped} 条跨页重复的页眉/页脚/页码行"),
        ));
    }
    let total_chars: usize = pages
        .iter()
        .map(|p| p.lines.iter().map(|l| l.chars.len()).sum::<usize>())
        .sum();
    if total_chars == 0 {
        return Err(BuildError::Source(
            "疑似扫描版 PDF（无可提取文字）——需要 OCR 后再转换".into(),
        ));
    }
    if garbled > 0 {
        rep.report(Warning::new(
            WarningCode::PdfGarbledText,
            Some(key.clone()),
            format!("剔除 {garbled} 处无法映射字形（源缺 ToUnicode，原会显示为乱码）"),
        ));
    }
    Ok(())
}

/// 嵌入位图高度过滤（10-contracts「嵌入图过滤」）：放置高度 ≤ 32pt（约
/// 三行正文）的嵌入图判非内容图剔除——z-lib 类源把页码/项目符号/文字行
/// 光栅化成微型与细长位图。返回剔除数；区域截图路线不受影响。
fn filter_small_images(pages: &mut [RawPage]) -> usize {
    const MAX_H: f32 = 32.0;
    let mut dropped = 0usize;
    for page in pages.iter_mut() {
        let before = page.images.len();
        page.images
            .retain(|img| img.region || img.y1 - img.y0 > MAX_H);
        dropped += before - page.images.len();
    }
    dropped
}

/// 图形区域检测（表格/矢量）→ 截图追加进 images；返回装饰剔除量
///（warning 由 load 与嵌入小图剔除合并汇总）。诊断行走 `diag`。
fn detect_regions(
    doc: &mupdf::Document,
    pages: &mut [RawPage],
    key: &SourceKey,
    rep: &mut reporter::Reporter<'_>,
    diag: Option<&DiagSink>,
) -> usize {
    // 先按页收集再落位，避免借用冲突。
    let mut diag_lines: Vec<String> = Vec::new();
    let page_regions: Vec<Vec<graphics::Region>> = (0..pages.len())
        .map(|pi| {
            let Some(mupdf_page) = doc.load_page(pi as i32).ok() else {
                return Vec::new();
            };
            let pixmap = mupdf_page.to_pixmap(
                // 144dpi：crop_png 的裁剪坐标按 pt×2 计（重渲染 144dpi 口径），
                // 源渲染必须同倍率——曾用 1.0 致右半页区域裁剪越界被静默丢弃
                &mupdf::matrix::Matrix::new_scale(2.0, 2.0),
                &mupdf::colorspace::Colorspace::device_rgb(),
                false,
                false,
            );
            let Ok(pixmap) = pixmap else {
                return Vec::new();
            };
            let (regions, lines) = graphics::detect_page(&pages[pi], &pixmap, pi);
            diag_lines.extend(lines);
            regions
        })
        .collect();
    // 装饰过滤（浅底纹/同位水印/边框壳）先于落位——10-contracts「图形区域装饰过滤」
    let (page_regions, decor_skipped, decor_diag) =
        graphics::filter_decor(page_regions, pages.len());
    // 重叠区域去重（A ⊇ B 丢稀者）——C 形桥/图框双份的根因
    let (page_regions, dedup_lines) = graphics::dedup_regions(page_regions);
    let decor_skipped = decor_skipped + dedup_lines.len();
    diag_lines.extend(decor_diag);
    diag_lines.extend(dedup_lines);
    let mut table_shots = 0usize;
    let mut vector_shots = 0usize;
    for (pi, regions) in page_regions.into_iter().enumerate() {
        for region in regions {
            match region.kind {
                graphics::RegionKind::Table => table_shots += 1,
                graphics::RegionKind::Vector => vector_shots += 1,
            }
            pages[pi].images.push(RawImage {
                x0: region.rect.0,
                y0: region.rect.1,
                x1: region.rect.2,
                y1: region.rect.3,
                data: region.png,
                core: region.core,
                region: true,
            });
        }
    }
    if table_shots > 0 {
        rep.report(Warning::new(
            WarningCode::PdfTableSkipped,
            Some(key.clone()),
            format!("{table_shots} 处表格放弃语义重建，已按区域截图降级"),
        ));
    }
    if vector_shots > 0 {
        rep.report(Warning::new(
            WarningCode::PdfVectorRasterized,
            Some(key.clone()),
            format!("{vector_shots} 处矢量插图降级为位图"),
        ));
    }
    if let Some(d) = diag {
        for line in &diag_lines {
            d(line);
        }
    }
    decor_skipped
}

/// 页内图 → `{dir}{stem}.assets/img-{page:03}-{seq:03}.img` 资产键 +
/// 章节 src 表（与 assets 键同一编址空间，link-rewrite 相对解析命中）。
type BuiltAssets = (
    std::collections::BTreeMap<SourceKey, Asset>,
    Vec<Vec<String>>,
);

fn build_assets(pages: &[RawPage], rel: &RelPath) -> Result<BuiltAssets, BuildError> {
    let stem = stem_of(rel);
    let base = match rel.as_str().rfind('/') {
        Some(i) => rel.as_str()[..=i].to_string(),
        None => String::new(),
    };
    let mut img_srcs: Vec<Vec<String>> = Vec::with_capacity(pages.len());
    let mut assets: std::collections::BTreeMap<SourceKey, Asset> = Default::default();
    for (pi, page) in pages.iter().enumerate() {
        let mut srcs = Vec::with_capacity(page.images.len());
        for (seq, img) in page.images.iter().enumerate() {
            let name = format!("{stem}.assets/img-{pi:03}-{seq:03}.img");
            let akey = SourceKey::Path(
                RelPath::new(&format!("{base}{name}"))
                    .map_err(|e| BuildError::Source(format!("asset path invalid: {e}")))?,
            );
            assets.insert(
                akey.clone(),
                Asset {
                    source: akey,
                    data: AssetData::Owned(img.data.clone()),
                },
            );
            srcs.push(name);
        }
        img_srcs.push(srcs);
    }
    Ok((assets, img_srcs))
}

/// 书签树 → 章范围 + toc。无目标书签 → 纯分组节点 + StructureAmbiguous；
/// 无书签 → 单章（题取 metadata，缺省文件名 stem）。
fn build_ranges_and_toc(
    doc: &mupdf::Document,
    pages: &[RawPage],
    stem: &str,
    key: &SourceKey,
    rep: &mut reporter::Reporter<'_>,
) -> (Vec<Range>, Vec<TocItem>) {
    let outline = doc.outlines().unwrap_or_default();
    let mut ranges: Vec<Range> = Vec::new();
    let mut toc: Vec<TocItem> = Vec::new();
    for o in &outline {
        match outline_target(o, pages) {
            Some((page, y)) => {
                toc.push(TocItem {
                    chapter: Some(trans_epub_contract::ir::ChapterId(ranges.len() as u32)),
                    title: o.title.clone(),
                    children: toc_children(&o.down),
                });
                ranges.push(Range {
                    title: o.title.clone(),
                    page,
                    y,
                });
            }
            None => {
                rep.report(Warning::new(
                    WarningCode::StructureAmbiguous,
                    Some(key.clone()),
                    format!("书签「{}」无可解析目标，按纯分组标题处理", o.title),
                ));
                toc.push(TocItem {
                    chapter: None,
                    title: o.title.clone(),
                    children: toc_children(&o.down),
                });
            }
        }
    }
    if ranges.is_empty() {
        let title = doc_title(doc, stem);
        toc.push(TocItem {
            chapter: Some(trans_epub_contract::ir::ChapterId(0)),
            title: title.clone(),
            children: vec![],
        });
        ranges.push(Range {
            title,
            page: 0,
            y: 0.0,
        });
    }
    (ranges, toc)
}

/// 单章：语义流 → slug → 锚点解析 → HTML。标题位置记入 `head_pos`
///（GoTo 解析按同章过滤，先记后发顺序安全）。
#[allow(clippy::too_many_arguments)]
fn chapter_html(
    slices: &[(u32, structure::PageSlice<'_>)],
    ci: usize,
    stats: &structure::DocStats,
    heads: &structure::HeadLevels,
    img_srcs: &[Vec<String>],
    all_links: &[PageLink],
    head_pos: &mut Vec<HeadPos>,
    degraded: &mut usize,
    diag: Option<&DiagSink>,
) -> String {
    let flows = structure::flows_of_chapter(slices, stats, heads, diag);
    let mut anchorizer = Anchorizer::new();
    // 标题 slug（同章去重），下标即"第 N 个标题"——GoTo 才有锚点可指
    let mut slugs: Vec<String> = Vec::new();
    for flow in &flows {
        if let structure::Flow::Heading { text, .. } = flow {
            slugs.push(anchorizer.anchorize(&text.text));
        }
    }
    let mut hi = 0usize;
    for flow in &flows {
        if let structure::Flow::Heading { page, y, .. } = flow {
            head_pos.push(HeadPos {
                page: *page,
                y: *y,
                chapter: ci,
                slug: slugs[hi].clone(),
            });
            hi += 1;
        }
    }
    let resolver = |gid: u32| -> Option<String> { resolve_link(all_links, gid, ci, head_pos) };
    emit_html(&flows, &slugs, img_srcs, &resolver, degraded)
}

/// 元数据装配（10-contracts「元数据优先级」，pdf 特有反序）：title/作者/
/// 描述取配置非空值优先，回落 pdf 内嵌元数据（reportlab 类占位串
/// `"(anonymous)"`/`"(unspecified)"` 不透传），题最终回落 stem；
/// 语言链与 md 前端同口径（配置非空值优先，缺省 "en"）。
fn fill_meta(book: &mut BookDraft, doc: &mupdf::Document, stem: &str, config: &ResolvedConfig) {
    book.meta.title = config
        .book
        .title
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| doc_title(doc, stem));
    book.meta.language = config
        .book
        .language
        .clone()
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "en".to_string());
    if !config.book.authors.is_empty() {
        book.meta.authors = config.book.authors.clone();
    } else if let Ok(author) = doc.metadata(mupdf::document::MetadataName::Author) {
        if !author.is_empty() && author != "(anonymous)" {
            book.meta.authors = vec![author];
        }
    }
    if let Some(d) = config.book.description.clone().filter(|d| !d.is_empty()) {
        book.meta.description = Some(d);
    } else if let Ok(subject) = doc.metadata(mupdf::document::MetadataName::Subject) {
        if !subject.is_empty() && subject != "(anonymous)" && subject != "(unspecified)" {
            book.meta.description = Some(subject);
        }
    }
}

// —— 章节切分 ——

struct Range {
    title: String,
    page: u32,
    y: f32,
}

struct HeadPos {
    page: u32,
    y: f32,
    chapter: usize,
    slug: String,
}

fn outline_target(o: &mupdf::Outline, pages: &[RawPage]) -> Option<(u32, f32)> {
    let dest = o.dest.as_ref()?;
    let page = dest.loc.page_number;
    if page as usize >= pages.len() {
        return None;
    }
    let y = match dest.kind {
        mupdf::destination::DestinationKind::XYZ { top, .. }
        | mupdf::destination::DestinationKind::FitH { top } => top.unwrap_or(0.0),
        _ => 0.0,
    };
    Some((page, y.max(0.0)))
}

/// 书签子树 → 纯分组 TocItem。无子节点的分组项（叶书签）不产出——
/// nav schema 里 span 叶子非法（RSC-005），其内容本就在父章内。
fn toc_children(down: &[mupdf::Outline]) -> Vec<TocItem> {
    down.iter()
        .filter_map(|o| {
            let children = toc_children(&o.down);
            if children.is_empty() {
                return None;
            }
            Some(TocItem {
                chapter: None,
                title: o.title.clone(),
                children,
            })
        })
        .collect()
}

fn doc_title(doc: &mupdf::Document, stem: &str) -> String {
    match doc.metadata(mupdf::document::MetadataName::Title) {
        Ok(t) if !t.is_empty() && t != "(anonymous)" => t,
        _ => stem.to_string(),
    }
}

/// 页 → 章切片：章起点 (page, y) 处切分；起点前内容归前章。
/// 浮点仅比较（total_cmp），无哈希、无不稳定排序面。
fn assign_slices<'a>(
    pages: &'a [RawPage],
    ranges: &[Range],
    diag: Option<&DiagSink>,
) -> Vec<Vec<(u32, structure::PageSlice<'a>)>> {
    // 每页的区域截图 rect + 墨迹核心（正文剔除用；嵌入图不剔正文）
    let region_rects: Vec<Vec<RegionBox>> = pages
        .iter()
        .map(|p| {
            p.images
                .iter()
                .filter(|i| i.region)
                .map(|i| RegionBox {
                    rect: (i.x0, i.y0, i.x1, i.y1),
                    core: i.core,
                })
                .collect()
        })
        .collect();
    let mut out: Vec<Vec<(u32, structure::PageSlice<'a>)>> =
        (0..ranges.len()).map(|_| Vec::new()).collect();
    for (pi, page) in pages.iter().enumerate() {
        let mut bounds: Vec<(f32, usize)> = ranges
            .iter()
            .enumerate()
            .filter(|(_, r)| r.page as usize == pi)
            .map(|(i, r)| (r.y, i))
            .collect();
        bounds.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut prev_y = f32::NEG_INFINITY;
        let mut prev_ch = ranges.iter().rposition(|r| (r.page as usize) < pi);
        const EPS: f32 = 0.5;
        for &(y, ch) in &bounds {
            if let Some(c) = prev_ch {
                push_slice(
                    &mut out[c],
                    pi,
                    page,
                    prev_y,
                    y - EPS,
                    &region_rects[pi],
                    diag,
                );
            }
            prev_y = y - EPS;
            prev_ch = Some(ch);
        }
        if let Some(c) = prev_ch {
            push_slice(
                &mut out[c],
                pi,
                page,
                prev_y,
                f32::INFINITY,
                &region_rects[pi],
                diag,
            );
        }
    }
    out
}

/// 区域截图的两个矩形：`rect` 裁剪/让位用，`core` 正文剔除用。
#[derive(Clone, Copy)]
struct RegionBox {
    rect: (f32, f32, f32, f32),
    core: (f32, f32, f32, f32),
}

/// 正文形态：行宽 ≥ 50% 页宽且非等宽——区域 rect 吞进但核心之外时受保护；
/// 短行（图内标签）不受保护照剔。
fn body_like(line: &RawLine, page: &RawPage) -> bool {
    let (x0, _, x1, _) = graphics::line_rect(line);
    x1 - x0 >= BODY_LIKE_WIDTH * page.width && !structure::line_mono(line)
}

/// 正文形态行宽下限（页宽占比）。
const BODY_LIKE_WIDTH: f32 = 0.5;

fn push_slice<'a>(
    out: &mut Vec<(u32, structure::PageSlice<'a>)>,
    pi: usize,
    page: &'a RawPage,
    y_from: f32,
    y_to: f32,
    regions: &[RegionBox],
    diag: Option<&DiagSink>,
) {
    const DROP_COV: f32 = 0.7;
    let lines: Vec<&RawLine> = page
        .lines
        .iter()
        .filter(|l| l.y >= y_from && l.y < y_to)
        .filter(|l| {
            if regions.is_empty() {
                return true;
            }
            // 区域文字剔除（10-contracts「区域与正文互斥」②）：行被区域
            // 截图 rect 覆盖 ≥0.7 → 该行以截图为唯一呈现，不进正文流
            //（OSTEP 表格行 / SA 图内标签"图文双份"的根因）；部分交叠保留。
            // 墨迹核心防线：rect 吞进但核心覆盖 <0.7 的满宽正文行保留——
            // 水印桥接撑大 bbox 时剔除会把"重复"变成"丢失"
            let lr = graphics::line_rect(l);
            let la = graphics::rect_area(lr);
            if la <= 0.0 {
                return true;
            }
            for rg in regions {
                let cov = graphics::rect_inter(lr, rg.rect) / la;
                if cov < DROP_COV {
                    continue;
                }
                let core_cov = graphics::rect_inter(lr, rg.core) / la;
                if core_cov < DROP_COV && body_like(l, page) {
                    if let Some(d) = diag {
                        d(&format!(
                            "pdf p{pi} text-keep ({:.0},{:.0},{:.0},{:.0}) cov {cov:.2} core {core_cov:.2} 正文形态",
                            lr.0, lr.1, lr.2, lr.3
                        ));
                    }
                    continue;
                }
                if let Some(d) = diag {
                    d(&format!(
                        "pdf p{pi} text-exclude ({:.0},{:.0},{:.0},{:.0}) cov {cov:.2}",
                        lr.0, lr.1, lr.2, lr.3
                    ));
                }
                return false;
            }
            true
        })
        .collect();
    let images: Vec<(usize, (f32, f32, f32, f32))> = page
        .images
        .iter()
        .enumerate()
        .filter(|(_, im)| im.y0 >= y_from && im.y0 < y_to)
        .map(|(i, im)| (i, (im.x0, im.y0, im.x1, im.y1)))
        .collect();
    if lines.is_empty() && images.is_empty() {
        return;
    }
    out.push((pi as u32, structure::PageSlice { lines, images }));
}

// —— 链接解析与 HTML 生成 ——

/// GoTo → 同章标题锚点（同页最近、72pt 容差）；URI 原样；其余 None（降级）。
fn resolve_link(links: &[PageLink], gid: u32, chapter: usize, heads: &[HeadPos]) -> Option<String> {
    match &links.get(gid as usize)?.kind {
        LinkKind::Uri(u) => Some(u.clone()),
        LinkKind::Goto { y: None, .. } => None,
        LinkKind::Goto { page, y: Some(ty) } => heads
            .iter()
            .filter(|h| h.page == *page)
            .min_by(|a, b| (a.y - ty).abs().total_cmp(&(b.y - ty).abs()))
            .filter(|h| (h.y - ty).abs() <= 72.0 && h.chapter == chapter)
            .map(|h| format!("#{}", h.slug)),
    }
}

fn emit_html(
    flows: &[structure::Flow],
    slugs: &[String],
    img_srcs: &[Vec<String>],
    resolver: &dyn Fn(u32) -> Option<String>,
    degraded: &mut usize,
) -> String {
    let mut out = String::new();
    let mut hi = 0usize;
    for flow in flows {
        match flow {
            structure::Flow::Heading { level, text, .. } => {
                let slug = slugs[hi].clone();
                hi += 1;
                out.push_str(&format!("<h{level} id=\"{slug}\">"));
                out.push_str(&inline_html(&text.text, &text.spans, resolver, degraded));
                out.push_str(&format!("</h{level}>\n"));
            }
            structure::Flow::Para(text) => {
                out.push_str("<p>");
                out.push_str(&inline_html(&text.text, &text.spans, resolver, degraded));
                out.push_str("</p>\n");
            }
            structure::Flow::Code(code) => {
                out.push_str("<pre><code>");
                out.push_str(&escape_html(code));
                out.push_str("</code></pre>\n");
            }
            structure::Flow::Image { page, index, w, h } => {
                // 页提取失败的页无图，跳过；印刷尺寸属性 1pt=1px（50-writer.md）
                if let Some(src) = img_srcs.get(*page as usize).and_then(|v| v.get(*index)) {
                    out.push_str(&format!(
                        "<figure class=\"pdf-fig\"><img src=\"{src}\" alt=\"\" width=\"{w}\" height=\"{h}\"/></figure>\n"
                    ));
                }
            }
        }
    }
    out
}

/// 文本 + 链接跨度 → 内联 HTML；解析失败的链接降级纯文本并计数。
fn inline_html(
    text: &str,
    spans: &[(u32, u32, u32)],
    resolver: &dyn Fn(u32) -> Option<String>,
    degraded: &mut usize,
) -> String {
    let mut out = String::new();
    let mut pos = 0u32;
    for &(s, e, gid) in spans {
        if s < pos || e > text.len() as u32 || s >= e {
            continue; // 构造上不应发生的跨度，防御性跳过
        }
        out.push_str(&escape_html(&text[pos as usize..s as usize]));
        let inner = escape_html(&text[s as usize..e as usize]);
        match resolver(gid) {
            Some(href) => out.push_str(&format!("<a href=\"{}\">{inner}</a>", escape_html(&href))),
            None => {
                *degraded += 1;
                out.push_str(&inner);
            }
        }
        pos = e;
    }
    out.push_str(&escape_html(&text[pos as usize..]));
    out
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

// —— 输入识别与辅助 ——

fn find_pdf(source: &Source) -> Option<(RelPath, Vec<u8>)> {
    let Source::Vfs(arc) = source else {
        return None;
    };
    let vfs: &dyn Vfs = arc.as_ref();
    let entries = vfs.walk().ok()?;
    let mut pdfs = entries
        .into_iter()
        .filter(|e| e.path.file_name().to_ascii_lowercase().ends_with(".pdf"))
        .collect::<Vec<_>>();
    if pdfs.len() != 1 {
        return None;
    }
    let entry = pdfs.swap_remove(0);
    let bytes = vfs.read(&entry.path).ok()?;
    Some((entry.path, bytes))
}

fn open_doc(bytes: &[u8]) -> Result<mupdf::Document, BuildError> {
    mupdf::Document::from_copied_bytes(bytes, "application/pdf")
        .map_err(|e| BuildError::Source(format!("pdf 打开失败: {e}")))
}

fn single_item(rel: &RelPath, key: &SourceKey) -> Vec<OutlineItem> {
    vec![OutlineItem {
        title: stem_of(rel),
        source: key.clone(),
        children: vec![],
    }]
}

fn outline_tree(ols: &[mupdf::Outline], key: &SourceKey) -> Vec<OutlineItem> {
    ols.iter()
        .map(|o| OutlineItem {
            title: o.title.clone(),
            source: key.clone(),
            children: outline_tree(&o.down, key),
        })
        .collect()
}

fn stem_of(rel: &RelPath) -> String {
    let name = rel.file_name();
    match name.rfind('.') {
        Some(i) => name[..i].to_string(),
        None => name.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trans_epub_contract::progress::NoProgress;

    fn fixture_doc() -> mupdf::Document {
        let bytes = include_bytes!("../../../tests/fixtures/pdf/golden/golden.pdf");
        open_doc(bytes).expect("golden fixture opens")
    }

    #[test]
    fn report_failed_pages_warns_per_page_and_fails_when_all_lost() {
        let doc = fixture_doc();
        assert_eq!(doc.page_count().unwrap_or(0), 3, "夹具 3 页");
        let key = SourceKey::Path(RelPath::new("golden.pdf").expect("valid rel path"));

        let mut warnings = Vec::new();
        {
            let mut rep = reporter::Reporter::new(&mut warnings, &NoProgress);
            report_failed_pages(&[0, 2], &doc, &key, &mut rep).expect("部分页失败应容忍");
        }
        assert_eq!(warnings.len(), 2, "逐页告警: {warnings:?}");
        assert_eq!(warnings[0].code, WarningCode::PageExtractFailed);
        assert!(
            warnings[0].message.contains("第 1 页"),
            "{}",
            warnings[0].message
        );
        assert!(
            warnings[1].message.contains("第 3 页"),
            "{}",
            warnings[1].message
        );

        let mut warnings = Vec::new();
        let mut rep = reporter::Reporter::new(&mut warnings, &NoProgress);
        let err =
            report_failed_pages(&[0, 1, 2], &doc, &key, &mut rep).expect_err("全部页失败应致命");
        assert!(err.to_string().contains("全部失败"), "{err}");
    }

    #[test]
    fn inline_html_keeps_text_and_counts_degraded_when_link_unresolved() {
        let mut degraded = 0usize;
        let html = inline_html(
            "see here now",
            &[(4, 8, 7)],
            &|_: u32| -> Option<String> { None },
            &mut degraded,
        );
        assert_eq!(html, "see here now", "解析失败的链接降级为纯文本: {html}");
        assert_eq!(degraded, 1);
    }

    #[test]
    fn inline_html_skips_malformed_spans_defensively() {
        let mut degraded = 0usize;
        // (10,12) 越界、(2,1) 逆序、(0,2) 落在已消费区——构造上不应出现的跨度
        // 防御性跳过；(4,6) 有效且解析成锚点
        let html = inline_html(
            "abcdef",
            &[(10, 12, 0), (2, 1, 1), (4, 6, 4), (0, 2, 3)],
            &|_: u32| -> Option<String> { Some("#x".to_string()) },
            &mut degraded,
        );
        assert_eq!(html, r##"abcd<a href="#x">ef</a>"##, "{html}");
        assert_eq!(degraded, 0);
    }

    #[test]
    fn sanitize_warns_garbled_count_after_scan_reject() {
        // 剔除制乱码防线：计数 N>0 → 一条汇总 warning（顺序在扫描版判定之后）
        let key = SourceKey::Path(RelPath::new("t.pdf").expect("valid rel path"));
        let mut pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![RawLine {
                y: 100.0,
                chars: "正文"
                    .chars()
                    .map(|ch| RawChar {
                        ch,
                        x: 0.0,
                        w: 5.0,
                        size: 10.0,
                        mono: false,
                        bold: false,
                        link: None,
                    })
                    .collect(),
            }],
            images: vec![],
            links: vec![],
            noise: vec![],
        }];
        let mut warnings = Vec::new();
        {
            let mut rep = reporter::Reporter::new(&mut warnings, &NoProgress);
            sanitize_pages(&mut pages, &key, 7, &[], &mut rep, None).expect("容忍轨不中止");
        }
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(warnings[0].code, WarningCode::PdfGarbledText);
        assert!(
            warnings[0].message.contains("7 处"),
            "{}",
            warnings[0].message
        );
    }

    #[test]
    fn sanitize_zero_count_emits_no_garbled_warning() {
        let key = SourceKey::Path(RelPath::new("t.pdf").expect("valid rel path"));
        let mut pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![RawLine {
                y: 100.0,
                chars: "正文"
                    .chars()
                    .map(|ch| RawChar {
                        ch,
                        x: 0.0,
                        w: 5.0,
                        size: 10.0,
                        mono: false,
                        bold: false,
                        link: None,
                    })
                    .collect(),
            }],
            images: vec![],
            links: vec![],
            noise: vec![],
        }];
        let mut warnings = Vec::new();
        {
            let mut rep = reporter::Reporter::new(&mut warnings, &NoProgress);
            sanitize_pages(&mut pages, &key, 0, &[], &mut rep, None).expect("干净书零告警");
        }
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn filter_small_images_drops_only_short_embedded() {
        // 高度过滤口径（10-contracts「嵌入图过滤」）：h ≤ 32pt 的嵌入位图剔
        // （z-lib 类页码/圈号/文字条带），h=33 边界留、区域截图路线不受影响
        let img = |h: f32, region: bool| RawImage {
            x0: 0.0,
            y0: 0.0,
            x1: 100.0,
            y1: h,
            data: vec![],
            core: (0.0, 0.0, 100.0, h),
            region,
        };
        let mut pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![],
            images: vec![img(32.0, false), img(33.0, false), img(10.0, true)],
            links: vec![],
            noise: vec![],
        }];
        let dropped = filter_small_images(&mut pages);
        assert_eq!(dropped, 1, "仅 h≤32 的嵌入图被剔");
        let hs: Vec<f32> = pages[0].images.iter().map(|i| i.y1 - i.y0).collect();
        assert_eq!(hs, vec![33.0, 10.0], "h=33 与区域截图必须保留");
    }

    #[test]
    fn assign_slices_eps_keeps_preheading_line_in_previous_chapter() {
        // 同页两章起点 y=10/50：EPS 0.5 使 ch0 切片到 9.5——y=9.8 的行归
        // ch0（变异 EPS→0 即把该行丢出所有切片）
        let mk = |y: f32, text: &str| RawLine {
            y,
            chars: text
                .chars()
                .map(|ch| RawChar {
                    ch,
                    x: 0.0,
                    w: 5.0,
                    size: 10.0,
                    mono: false,
                    bold: false,
                    link: None,
                })
                .collect(),
        };
        let pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![mk(9.8, "edge"), mk(60.0, "tail")],
            images: vec![],
            links: vec![],
            noise: vec![],
        }];
        let ranges = vec![
            Range {
                title: "a".into(),
                page: 0,
                y: 10.0,
            },
            Range {
                title: "b".into(),
                page: 0,
                y: 50.0,
            },
        ];
        let out = assign_slices(&pages, &ranges, None);
        let texts = |sl: &Vec<(u32, structure::PageSlice<'_>)>| -> Vec<String> {
            sl.iter()
                .flat_map(|(_, s)| s.lines.iter())
                .map(|l| restore::line_text(&l.chars).text)
                .collect()
        };
        assert_eq!(texts(&out[0]), ["edge"], "EPS 外扩把起点前一行留给前章");
        assert_eq!(texts(&out[1]), ["tail"]);
    }

    #[test]
    fn assign_slices_drops_lines_covered_by_region_screenshots() {
        // 区域文字剔除：被区域截图 rect 覆盖 ≥70% 的行不进正文流
        //（OSTEP 表格行/SA 图内标签"图文双份"的根因）；30% 部分交叠保留
        let mk = |y: f32, text: &str| RawLine {
            y,
            chars: text
                .chars()
                .enumerate()
                .map(|(i, ch)| RawChar {
                    ch,
                    x: 60.0 + i as f32 * 8.0,
                    w: 8.0,
                    size: 10.0,
                    mono: false,
                    bold: false,
                    link: None,
                })
                .collect(),
        };
        let region_img = |region: bool| RawImage {
            x0: 50.0,
            y0: 95.0,
            x1: 300.0,
            y1: 205.0,
            data: vec![],
            core: (50.0, 95.0, 300.0, 205.0),
            region,
        };
        let pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![
                mk(110.0, "row1"), // 框 100..110 全含于区域 y 95..205 → 剔
                mk(220.0, "para"), // 区外 → 留
                mk(212.0, "half"), // 顶 202..212 与区域底 205 交 3pt/10pt=30% → 留
            ],
            images: vec![region_img(true)],
            links: vec![],
            noise: vec![],
        }];
        let ranges = vec![Range {
            title: "a".into(),
            page: 0,
            y: 0.0,
        }];
        let out = assign_slices(&pages, &ranges, None);
        let texts: Vec<String> = out[0]
            .iter()
            .flat_map(|(_, s)| s.lines.iter())
            .map(|l| restore::line_text(&l.chars).text)
            .collect();
        assert_eq!(
            texts,
            ["para", "half"],
            "区域覆盖行剔除、部分交叠保留: {texts:?}"
        );
    }

    #[test]
    fn assign_slices_keeps_body_lines_outside_region_core() {
        // 墨迹核心防线（10-contracts「区域与正文互斥」）：区域 rect 吞进但
        // 核心之外的满宽正文行保留（水印桥接撑大 bbox 的讽刺框下两行）；
        // 核心内的行与核心外的短行（图内标签）照剔
        let mk = |y: f32, text: &str| RawLine {
            y,
            chars: text
                .chars()
                .enumerate()
                .map(|(i, ch)| RawChar {
                    ch,
                    x: 60.0 + i as f32 * 8.0,
                    w: 8.0,
                    size: 10.0,
                    mono: false,
                    bold: false,
                    link: None,
                })
                .collect(),
        };
        let long = "body line wide enough to be prose.."; // 35 字 ×8 = 280 ≥ 50%×500
        let pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![
                mk(110.0, "row1"), // 核心内 → 剔
                mk(190.0, long),   // rect 内核心外、满宽 → 留（text-keep）
                mk(200.0, "lbl"),  // rect 内核心外、短 → 剔（标签）
                mk(220.0, "para"), // 区外 → 留
            ],
            images: vec![RawImage {
                x0: 50.0,
                y0: 95.0,
                x1: 300.0,
                y1: 205.0,
                data: vec![],
                core: (50.0, 95.0, 300.0, 160.0),
                region: true,
            }],
            links: vec![],
            noise: vec![],
        }];
        let ranges = vec![Range {
            title: "a".into(),
            page: 0,
            y: 0.0,
        }];
        let out = assign_slices(&pages, &ranges, None);
        let texts: Vec<String> = out[0]
            .iter()
            .flat_map(|(_, s)| s.lines.iter())
            .map(|l| restore::line_text(&l.chars).text)
            .collect();
        assert_eq!(texts, [long, "para"], "{texts:?}");
    }

    #[test]
    fn resolve_link_72pt_tolerance_boundary_and_cross_chapter() {
        let heads = vec![
            HeadPos {
                page: 0,
                y: 100.0,
                chapter: 0,
                slug: "h0".into(),
            },
            HeadPos {
                page: 0,
                y: 300.0,
                chapter: 1,
                slug: "h1".into(),
            },
        ];
        let mk = |y: f32| PageLink {
            rect: (0.0, 0.0, 10.0, 10.0),
            kind: LinkKind::Goto {
                page: 0,
                y: Some(y),
            },
        };
        // 恰好 72pt 差：闭区间内（变异 <= → < 即红）
        let links = vec![mk(172.0)];
        assert_eq!(
            resolve_link(&links, 0, 0, &heads).as_deref(),
            Some("#h0"),
            "72pt 恰达容差应解析"
        );
        // 超差
        let links = vec![mk(173.0)];
        assert_eq!(resolve_link(&links, 0, 0, &heads), None);
        // 同页异章标题不指（chapter 过滤；300-72=228 恰达但属 ch1）
        let links = vec![mk(228.0)];
        assert_eq!(resolve_link(&links, 0, 0, &heads), None);
    }

    #[test]
    fn inline_html_adjacent_spans_advance_position() {
        let mut degraded = 0usize;
        let html = inline_html(
            "abcd",
            &[(0, 2, 7), (2, 4, 7)],
            &|_: u32| -> Option<String> { Some("#x".to_string()) },
            &mut degraded,
        );
        assert_eq!(
            html, r##"<a href="#x">ab</a><a href="#x">cd</a>"##,
            "紧邻跨度无缝衔接（pos 推进钉子）: {html}"
        );
        assert_eq!(degraded, 0);
    }
}
