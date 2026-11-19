//! epub 前端（第五前端）：EPUB → BookDraft 重整（reflowable-only 第一档，
//! "半成品 EPUB 进、干净 EPUB3 出"）。契约口径 10-contracts「epub 前端」；
//! 实现形态 30-frontends「epub 前端」。
//!
//! 编址：`Chapter.source` 与资产键统一 zip 内部路径（RelPath）——章节间
//! 相对引用以章节 source 所在目录为基解析（refs::resolve_rel），link-
//! rewrite Path 世界语义零改动。失败双轨：DRM / spine 空 / OPF 缺失 /
//! 容器配额违例 → 致命轨；单章解析失败 → warning 跳过（义务 5）。

mod clean;
mod container;
mod opf;
mod toc;

use std::collections::BTreeMap;

use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::error::{BuildError, Warning, WarningCode};
use trans_epub_contract::frontend::{Frontend, LoadEnv, Outline, OutlineItem, Probe};
use trans_epub_contract::ir::{Asset, AssetData, BookDraft, ChapterId, SourceKey, TocItem};
use trans_epub_contract::source::{RelPath, Source, Vfs};

use crate::frontends::epub::container::EpubContainer;
use crate::frontends::epub::opf::{EncryptionInfo, OpfPackage};
use crate::frontends::epub::toc::TocEntry;
use crate::refs;
use crate::reporter;

/// OCF 固定入口（EPUB3/EPUB2 同）。
const CONTAINER_XML: &str = "META-INF/container.xml";
const ENCRYPTION_XML: &str = "META-INF/encryption.xml";

/// Vfs 内恰好一个 `.epub` 才命中（0 或 ≥2 → 不认；pdf 前端同款）。
pub struct EpubFrontend;

impl Frontend for EpubFrontend {
    fn name(&self) -> &'static str {
        "epub"
    }

    fn probe(&self, source: &Source, _config: &ResolvedConfig) -> Probe {
        let Some((rel, bytes)) = find_epub(source) else {
            return Probe::NoMatch;
        };
        let key = SourceKey::Path(rel.clone());
        let Ok(mut container) = EpubContainer::open(bytes) else {
            // 容器不可读（畸形/配额违例）→ 认（.epub 扩展是强信号，pdf
            // 前端"打不开仍认"同款），具体死因由 load 致命轨给出——probe
            // 若在此 NoMatch，"无前端命中"会把死因吞掉
            return degraded_outline(&rel, &key, "zip 容器不可读（probe 预览降级）");
        };
        let container_rel = RelPath::new(CONTAINER_XML).expect("const path valid");
        let opf_rel = container
            .read(&container_rel)
            .ok()
            .and_then(|b| opf::rootfile_path(&b))
            .and_then(|h| RelPath::new(&h).ok());
        let Some(opf_rel) = opf_rel else {
            if !container.contains(&container_rel) {
                // zip 可读但无 container.xml → 不是 EPUB（双判据不满足），
                // 这是唯一落 NoMatch 的分支
                return Probe::NoMatch;
            }
            // 条目在但解析不出 rootfile → 认（扩展名 + 实证成立），load 给致命轨
            return degraded_outline(
                &rel,
                &key,
                "container.xml 无法解析出 rootfile（probe 预览降级）",
            );
        };
        let pkg = container
            .read(&opf_rel)
            .ok()
            .and_then(|b| opf::parse(&b).ok());
        let Some(pkg) = pkg else {
            return degraded_outline(&rel, &key, "OPF package 缺失或无法解析（probe 预览降级）");
        };
        let toc_info = load_toc_entries(&mut container, &pkg, &opf_rel);
        let items = outline_items(&pkg, &toc_info, &opf_rel);
        Probe::Matched {
            outline: Outline {
                kind: "epub",
                items,
                warnings: Vec::new(),
            },
        }
    }

    fn load(&self, source: &Source, env: &LoadEnv<'_>) -> Result<BookDraft, BuildError> {
        let Some((rel, bytes)) = find_epub(source) else {
            return Err(BuildError::Source(
                "epub frontend requires exactly one .epub file".into(),
            ));
        };
        let epub_key = SourceKey::Path(rel.clone());
        let mut container = EpubContainer::open(bytes)?;
        let container_rel = RelPath::new(CONTAINER_XML).expect("const path valid");
        let opf_rel = container
            .read(&container_rel)
            .ok()
            .and_then(|b| opf::rootfile_path(&b))
            .and_then(|h| RelPath::new(&h).ok())
            .ok_or_else(|| {
                BuildError::Source("epub container.xml 缺失或无法解析出 rootfile".into())
            })?;
        let pkg = container
            .read(&opf_rel)
            .and_then(|b| opf::parse(&b))
            .map_err(|e| {
                BuildError::Source(format!(
                    "epub OPF（{}）缺失或无法解析: {e}",
                    opf_rel.as_str()
                ))
            })?;
        if pkg.items.is_empty() || pkg.spine.is_empty() {
            return Err(BuildError::Source("epub manifest 或 spine 为空".into()));
        }
        if let Some(d) = env.diag.as_ref() {
            d(&format!(
                "epub container entries={} manifest={} spine={}",
                container.len(),
                pkg.items.len(),
                pkg.spine.len()
            ));
        }

        // manifest id → 条目 href 解析路径（资产/封面判定共用）
        let mut item_paths: BTreeMap<RelPath, usize> = BTreeMap::new();
        for (idx, item) in pkg.items.iter().enumerate() {
            if let Some(p) = refs::resolve_rel(&opf_rel, &item.href) {
                item_paths.insert(p, idx);
            }
        }

        // encryption 判定：加密状态不明（解析失败）即致命；spine 内容文档
        // 命中非字体算法加密 → DRM 致命轨（契约「失败双轨」细化口径）
        let enc_rel = RelPath::new(ENCRYPTION_XML).expect("const path valid");
        let enc = if container.contains(&enc_rel) {
            let enc_bytes = container.read(&enc_rel)?;
            Some(opf::parse_encryption(&enc_bytes)?)
        } else {
            None
        };
        let enc = enc.unwrap_or_default();
        let mut drm_hits = Vec::new();
        for s in &pkg.spine {
            if let Some(item) = pkg.items.iter().find(|i| i.id == s.idref) {
                if let Some(path) = refs::resolve_rel(&opf_rel, &item.href) {
                    if enc.is_drm(path.as_str()) {
                        drm_hits.push(path);
                    }
                }
            }
        }
        if !drm_hits.is_empty() {
            let names = drm_hits
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(BuildError::Source(format!(
                "epub DRM：spine 内容文档被加密（{names}），不解不试"
            )));
        }

        let mut book = BookDraft::default();
        let mut warns = Vec::new();
        let mut rep = reporter::Reporter::new(&mut warns, env.progress);
        let ctx = PackageCtx {
            pkg: &pkg,
            item_paths: &item_paths,
            enc: &enc,
        };

        // toc（EPUB3 nav / EPUB2 ncx 双轨；缺失不致命）
        let toc_info = load_toc_entries(&mut container, &pkg, &opf_rel);

        // spine → 章节（spine 顺序即书序；linear="no" 跳过 + 汇总）
        let mut path_to_chapter: BTreeMap<RelPath, ChapterId> = BTreeMap::new();
        let mut skipped: Vec<String> = Vec::new();
        let mut linear_skipped: Vec<String> = Vec::new();
        let mut lossy_count = 0usize;
        let total = pkg.spine.len() as u64;
        for (idx, s) in pkg.spine.iter().enumerate() {
            if env.progress.is_cancelled() {
                return Err(BuildError::Cancelled);
            }
            let Some(item) = pkg.items.iter().find(|i| i.id == s.idref) else {
                skipped.push(format!("spine idref「{}」在 manifest 中不存在", s.idref));
                continue;
            };
            if !s.linear {
                linear_skipped.push(item.href.clone());
                continue;
            }
            if !is_content_type(&item.media_type) {
                skipped.push(format!(
                    "{}（media-type {} 非内容文档）",
                    item.href, item.media_type
                ));
                continue;
            }
            let Some(path) = refs::resolve_rel(&opf_rel, &item.href) else {
                skipped.push(format!("{}（href 无法解析）", item.href));
                continue;
            };
            let chapter_bytes = match container.read(&path) {
                Ok(b) => b,
                Err(e) => {
                    skipped.push(format!("{}（{e}）", path.as_str()));
                    continue;
                }
            };
            let ch = clean::clean_chapter(&chapter_bytes);
            if ch.lossy {
                lossy_count += 1;
            }
            // 章题链：toc 条目 > 章 XHTML 首个 h1 > 文件名 stem
            let title = toc_title_for(&toc_info, &path)
                .or(ch.h1)
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| stem_of(&path));
            let id = book.push_chapter(title, SourceKey::Path(path.clone()), ch.html);
            path_to_chapter.insert(path.clone(), id);
            register_refs(&mut book, &ch.refs, &path, &ctx, &mut container, &mut rep);
            env.progress.item(idx as u64 + 1, total, path.as_str());
        }
        if book.chapters.is_empty() {
            return Err(BuildError::Source(format!(
                "epub 全部章节解析失败或 spine 为空：{}",
                skipped.join("; ")
            )));
        }
        if !skipped.is_empty() {
            rep.report(Warning::new(
                WarningCode::EpubChapterSkipped,
                Some(epub_key.clone()),
                format!(
                    "{} 个 spine 条目跳过：{}",
                    skipped.len(),
                    skipped.join("; ")
                ),
            ));
        }
        if !linear_skipped.is_empty() {
            rep.report(Warning::new(
                WarningCode::EpubLinearSkipped,
                Some(epub_key.clone()),
                format!(
                    "{} 个 linear=\"no\" 条目跳过（非正文流）：{}",
                    linear_skipped.len(),
                    linear_skipped.join("; ")
                ),
            ));
        }
        if lossy_count > 0 {
            rep.report(Warning::new(
                WarningCode::EncodingLossy,
                Some(epub_key.clone()),
                format!("{lossy_count} 个内容文档解码有损（非法字节以 U+FFFD 替换）"),
            ));
        }

        register_cover(&mut book, &ctx, &mut container, &mut rep);
        book.toc = build_toc_items(&toc_info, &book, &mut rep, &epub_key);
        fill_meta(&mut book, &pkg, &rel, env.config);
        if let Some(d) = env.diag.as_ref() {
            d(&format!(
                "epub chapters={} assets={} skipped={} linear-skipped={}",
                book.chapters.len(),
                book.assets.len(),
                skipped.len(),
                linear_skipped.len()
            ));
        }
        book.warnings = warns;
        Ok(book)
    }
}

// ---------------------------------------------------------------------------
// 输入识别与包解析
// ---------------------------------------------------------------------------

fn find_epub(source: &Source) -> Option<(RelPath, Vec<u8>)> {
    let Source::Vfs(arc) = source else {
        return None;
    };
    let vfs: &dyn Vfs = arc.as_ref();
    let entries = vfs.walk().ok()?;
    let mut epubs = entries
        .into_iter()
        .filter(|e| e.path.file_name().to_ascii_lowercase().ends_with(".epub"))
        .collect::<Vec<_>>();
    if epubs.len() != 1 {
        return None;
    }
    let entry = epubs.swap_remove(0);
    let bytes = vfs.read(&entry.path).ok()?;
    Some((entry.path, bytes))
}

/// EPUB3 nav 优先、EPUB2 ncx 兜底；返回条目树与 toc 文档路径（href 解析基址）。
fn load_toc_entries(
    container: &mut EpubContainer,
    pkg: &OpfPackage,
    opf_rel: &RelPath,
) -> Option<(Vec<TocEntry>, RelPath)> {
    let nav_item = pkg
        .items
        .iter()
        .find(|i| i.properties.iter().any(|p| p == "nav"));
    if let Some(item) = nav_item {
        if let Some(path) = refs::resolve_rel(opf_rel, &item.href) {
            if let Ok(bytes) = container.read(&path) {
                if let Some(entries) = toc::parse_nav(&bytes) {
                    return Some((entries, path));
                }
            }
        }
    }
    let ncx_item = pkg
        .items
        .iter()
        .find(|i| Some(i.id.as_str()) == pkg.toc_id.as_deref())
        .or_else(|| {
            pkg.items
                .iter()
                .find(|i| i.media_type.eq_ignore_ascii_case("application/x-dtbncx"))
        });
    if let Some(item) = ncx_item {
        if let Some(path) = refs::resolve_rel(opf_rel, &item.href) {
            if let Ok(bytes) = container.read(&path) {
                if let Ok(Some(entries)) = toc::parse_ncx(&bytes) {
                    return Some((entries, path));
                }
            }
        }
    }
    None
}

fn is_content_type(media_type: &str) -> bool {
    media_type.eq_ignore_ascii_case("application/xhtml+xml")
        || media_type.eq_ignore_ascii_case("text/html")
}

// ---------------------------------------------------------------------------
// 资产登记（引用驱动；css/字体全丢口径不登记）
// ---------------------------------------------------------------------------

/// 资产/封面登记共用视图：包 + href 解析路径 + 加密判定。
struct PackageCtx<'a> {
    pkg: &'a OpfPackage,
    /// manifest href → pkg.items 下标。
    item_paths: &'a BTreeMap<RelPath, usize>,
    enc: &'a EncryptionInfo,
}

fn register_refs(
    book: &mut BookDraft,
    chapter_refs: &[String],
    chapter_path: &RelPath,
    ctx: &PackageCtx<'_>,
    container: &mut EpubContainer,
    rep: &mut reporter::Reporter<'_>,
) {
    for raw in chapter_refs {
        let Some(path) = refs::resolve_rel(chapter_path, raw) else {
            continue; // 纯锚点 / 外部 URL / 越界：不登记
        };
        let key = SourceKey::Path(path.clone());
        if book.assets.contains_key(&key) {
            continue;
        }
        // media-type 判定：manifest 条目按其值；无条目按扩展名兜底
        let media_type = ctx
            .item_paths
            .get(&path)
            .map(|&idx| ctx.pkg.items[idx].media_type.as_str());
        let is_image = match media_type {
            Some(mt) => mt.to_ascii_lowercase().starts_with("image/"),
            None => looks_like_image(&path),
        };
        if !is_image {
            continue; // css/字体/未知类型：全丢口径不登记
        }
        let data = if ctx.enc.is_drm(path.as_str()) {
            rep.report(Warning::new(
                WarningCode::EpubAssetMissing,
                Some(key.clone()),
                format!("资源被加密，降级 Missing: {}", path.as_str()),
            ));
            AssetData::Missing
        } else {
            match container.read(&path) {
                Ok(bytes) => AssetData::Owned(bytes),
                Err(_) => {
                    rep.report(Warning::new(
                        WarningCode::EpubAssetMissing,
                        Some(key.clone()),
                        format!("zip 容器无字节: {}", path.as_str()),
                    ));
                    AssetData::Missing
                }
            }
        };
        book.assets.insert(key.clone(), Asset { source: key, data });
    }
}

/// 封面：EPUB3 manifest `properties` 含 cover-image > EPUB2 `<meta
/// name="cover">`；字节缺失/被加密 → warning，不设 cover。
fn register_cover(
    book: &mut BookDraft,
    ctx: &PackageCtx<'_>,
    container: &mut EpubContainer,
    rep: &mut reporter::Reporter<'_>,
) {
    let cover_idx = ctx
        .pkg
        .items
        .iter()
        .position(|i| i.properties.iter().any(|p| p == "cover-image"))
        .or_else(|| {
            ctx.pkg
                .cover_id
                .as_deref()
                .and_then(|id| ctx.pkg.items.iter().position(|i| i.id == id))
        });
    let Some(idx) = cover_idx else {
        return;
    };
    let Some((path, _)) = ctx.item_paths.iter().find(|(_, v)| **v == idx) else {
        return;
    };
    let path = path.clone();
    let key = SourceKey::Path(path.clone());
    if ctx.enc.is_drm(path.as_str()) {
        rep.report(Warning::new(
            WarningCode::EpubAssetMissing,
            Some(key),
            format!("封面资源被加密，降级 Missing: {}", path.as_str()),
        ));
        return;
    }
    match container.read(&path) {
        Ok(bytes) => {
            book.assets.insert(
                key.clone(),
                Asset {
                    source: key.clone(),
                    data: AssetData::Owned(bytes),
                },
            );
            book.meta.cover = Some(key);
        }
        Err(_) => {
            rep.report(Warning::new(
                WarningCode::EpubAssetMissing,
                Some(key),
                format!("封面在 zip 容器无字节: {}", path.as_str()),
            ));
        }
    }
}

fn looks_like_image(path: &RelPath) -> bool {
    let name = path.file_name().to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp"]
        .iter()
        .any(|ext| name.ends_with(ext))
}

// ---------------------------------------------------------------------------
// toc → TocItem 与 outline
// ---------------------------------------------------------------------------

fn build_toc_items(
    toc_info: &Option<(Vec<TocEntry>, RelPath)>,
    book: &BookDraft,
    rep: &mut reporter::Reporter<'_>,
    epub_key: &SourceKey,
) -> Vec<TocItem> {
    let Some((entries, base)) = toc_info else {
        return Vec::new();
    };
    let mut unmatched = 0usize;
    let items = map_toc_entries(entries, base, book, &mut unmatched);
    if unmatched > 0 {
        rep.report(Warning::new(
            WarningCode::StructureAmbiguous,
            Some(epub_key.clone()),
            format!("{unmatched} 个 toc 条目未命中任何章节，已略去"),
        ));
    }
    items
}

fn map_toc_entries(
    entries: &[TocEntry],
    base: &RelPath,
    book: &BookDraft,
    unmatched: &mut usize,
) -> Vec<TocItem> {
    let mut out = Vec::new();
    for e in entries {
        let chapter = refs::resolve_rel(base, &e.href).and_then(|p| {
            let key = SourceKey::Path(p);
            book.chapters
                .iter()
                .position(|c| c.source == key)
                .map(|pos| ChapterId(pos as u32))
        });
        let children = map_toc_entries(&e.children, base, book, unmatched);
        match (chapter, e.title.is_empty()) {
            (Some(id), _) => {
                let title = if e.title.is_empty() {
                    book.chapters[id.0 as usize].title.clone()
                } else {
                    e.title.clone()
                };
                out.push(TocItem {
                    chapter: Some(id),
                    title,
                    children,
                });
            }
            (None, _) if !children.is_empty() => out.push(TocItem {
                chapter: None,
                title: e.title.clone(),
                children,
            }),
            (None, _) => *unmatched += 1,
        }
    }
    out
}

fn toc_title_for(toc_info: &Option<(Vec<TocEntry>, RelPath)>, path: &RelPath) -> Option<String> {
    let (entries, base) = toc_info.as_ref()?;
    let wanted = path.as_str();
    fn search(entries: &[TocEntry], base: &RelPath, wanted: &str) -> Option<String> {
        for e in entries {
            if let Some(p) = refs::resolve_rel(base, &e.href) {
                if p.as_str() == wanted {
                    return Some(e.title.clone());
                }
            }
            if let Some(t) = search(&e.children, base, wanted) {
                return Some(t);
            }
        }
        None
    }
    let title = search(entries, base, wanted)?;
    (!title.is_empty()).then_some(title)
}

/// probe outline：toc 条目树（解析基址 = toc 文档）；无 toc 回退 spine
/// href（题取 stem，解析基址 = OPF 目录）。
fn outline_items(
    pkg: &OpfPackage,
    toc_info: &Option<(Vec<TocEntry>, RelPath)>,
    opf_rel: &RelPath,
) -> Vec<OutlineItem> {
    let Some((entries, base)) = toc_info else {
        return pkg
            .spine
            .iter()
            .filter_map(|s| {
                let item = pkg.items.iter().find(|i| i.id == s.idref)?;
                let path = refs::resolve_rel(opf_rel, &item.href)?;
                Some(OutlineItem {
                    title: stem_of(&path),
                    source: SourceKey::Path(path),
                    children: Vec::new(),
                })
            })
            .collect();
    };
    entries.iter().map(|e| nav_outline(e, base)).collect()
}

fn nav_outline(e: &TocEntry, base: &RelPath) -> OutlineItem {
    let source = refs::resolve_rel(base, &e.href)
        .map(SourceKey::Path)
        .unwrap_or_else(|| SourceKey::Path(base.clone()));
    OutlineItem {
        title: e.title.clone(),
        source,
        children: e.children.iter().map(|c| nav_outline(c, base)).collect(),
    }
}

// ---------------------------------------------------------------------------
// 元数据（dc:* 源内优先，配置兜底——契约「元数据优先级」通用序）
// ---------------------------------------------------------------------------

fn fill_meta(book: &mut BookDraft, pkg: &OpfPackage, epub_rel: &RelPath, config: &ResolvedConfig) {
    let stem = stem_of(epub_rel);
    book.meta.title = pkg
        .title
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| config.book.title.clone().filter(|t| !t.is_empty()))
        .unwrap_or(stem);
    if !pkg.authors.is_empty() {
        book.meta.authors = pkg.authors.clone();
    } else if !config.book.authors.is_empty() {
        book.meta.authors = config.book.authors.clone();
    }
    book.meta.language = pkg
        .language
        .clone()
        .filter(|l| !l.is_empty())
        .or_else(|| config.book.language.clone().filter(|l| !l.is_empty()))
        .unwrap_or_else(|| "en".to_string());
    book.meta.description = pkg
        .description
        .clone()
        .filter(|d| !d.is_empty())
        .or_else(|| config.book.description.clone().filter(|d| !d.is_empty()));
}

// —— 小工具 ——

/// probe 降级预览：认下这个 .epub，单项 outline + StructureAmbiguous。
fn degraded_outline(rel: &RelPath, key: &SourceKey, message: &str) -> Probe {
    Probe::Matched {
        outline: Outline {
            kind: "epub",
            items: vec![OutlineItem {
                title: stem_of(rel),
                source: key.clone(),
                children: Vec::new(),
            }],
            warnings: vec![Warning::new(
                WarningCode::StructureAmbiguous,
                Some(key.clone()),
                message.to_string(),
            )],
        },
    }
}

fn stem_of(rel: &RelPath) -> String {
    let name = rel.file_name();
    match name.rfind('.') {
        Some(i) => name[..i].to_string(),
        None => name.to_string(),
    }
}
