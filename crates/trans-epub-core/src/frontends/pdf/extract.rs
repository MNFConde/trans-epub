//! 引擎提取：mupdf 结构化文本 → 页面中间模型。
//! 逐字符（origin/size/font）+ 行组装 + 链接（URI/GoTo）+ 嵌入图重渲染。
//! 单页失败由调用方记 warning 跳页（义务 5）。

use trans_epub_contract::error::BuildError;

use super::{LinkKind, PageLink, RawChar, RawImage, RawLine, RawPage};

/// 子集字体前缀（如 `AAAAAA+Consolas`）。
const SUBSET_PREFIX_LEN: usize = 7;

/// 等宽字体名标记（剥子集前缀 + 小写后包含判定）。
const MONO_MARKS: [&str; 6] = ["mono", "courier", "consol", "cascadia", "menlo", "fixed"];

pub(crate) fn pages(doc: &mupdf::Document) -> Result<(Vec<RawPage>, Vec<u32>, u32), BuildError> {
    let count = doc
        .page_count()
        .map_err(|e| BuildError::Source(format!("pdf page count failed: {e}")))?;
    let mut out = Vec::new();
    let mut failed = Vec::new();
    let mut garbled = 0u32;
    for i in 0..count {
        match page_of(doc, i) {
            Ok((p, g)) => {
                out.push(p);
                garbled += g;
            }
            Err(e) => {
                let _ = e; // 细节进 warning 汇总（mod.rs 统一报 PageExtractFailed）
                failed.push(i as u32);
            }
        }
    }
    Ok((out, failed, garbled))
}

/// 乱码字形（剔除制口径，10-contracts「乱码防线」）：U+FFFD 与私用区——
/// 源缺 ToUnicode 的豆腐块，读者无法可读，提取层剔除并计数。
fn is_garbled(ch: char) -> bool {
    ch == '\u{FFFD}' || matches!(ch as u32, 0xE000..=0xF8FF)
}

fn page_of(doc: &mupdf::Document, index: i32) -> Result<(RawPage, u32), String> {
    let page = doc
        .load_page(index)
        .map_err(|e| format!("load page {index}: {e}"))?;
    let bounds = page
        .bounds()
        .map_err(|e| format!("page {index} bounds: {e}"))?;
    let links = collect_links(&page)?;
    // PRESERVE_WHITESPACE(2) | PRESERVE_IMAGES(4)——mupdf-rs 未暴露
    // PRESERVE_IMAGES 常量，按位保留；缺它 stext 不产图块，嵌入图会
    // 漏提取还被图形差分误判成区域
    let flags = mupdf::text_page::TextPageFlags::from_bits_retain(0b110);
    let tp = page
        .to_text_page(flags)
        .map_err(|e| format!("page {index} text: {e}"))?;

    let mut lines = Vec::new();
    let mut images = Vec::new();
    let mut garbled = 0u32;
    for block in tp.blocks() {
        match block.r#type() {
            mupdf::text_page::TextBlockType::Text => {
                for tl in block.lines() {
                    let (chars, g) = collect_chars(&tl, &links);
                    garbled += g;
                    if !chars.is_empty() {
                        let y = tl.chars().next().map_or(0.0, |c| c.origin().y);
                        lines.push(RawLine { y, chars });
                    }
                }
            }
            mupdf::text_page::TextBlockType::Image => {
                let b = block.bounds();
                if let Some(img) = block.image() {
                    if let Ok(pm) = img.to_pixmap() {
                        if let Ok(data) = render_png(&pm) {
                            images.push(RawImage {
                                x0: b.x0,
                                y0: b.y0,
                                x1: b.x1,
                                y1: b.y1,
                                data,
                                region: false,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok((
        RawPage {
            width: bounds.x1 - bounds.x0,
            height: bounds.y1 - bounds.y0,
            lines,
            images,
            links,
        },
        garbled,
    ))
}

fn collect_chars(tl: &mupdf::text_page::TextLine<'_>, links: &[PageLink]) -> (Vec<RawChar>, u32) {
    let mut out = Vec::new();
    let mut garbled = 0u32;
    for c in tl.chars() {
        let Some(ch) = c.char() else { continue };
        if ch.is_control() && ch != '\t' {
            continue;
        }
        if is_garbled(ch) {
            garbled += 1;
            continue;
        }
        let quad = c.quad();
        let x = quad.ul.x;
        let w = quad.ur.x - quad.ul.x;
        let origin = c.origin();
        let link = links
            .iter()
            .position(|l| {
                origin.x >= l.rect.0 - 1.0
                    && origin.x <= l.rect.2 + 1.0
                    && origin.y >= l.rect.1 - 1.0
                    && origin.y <= l.rect.3 + 1.0
            })
            .map(|i| i as u32);
        let (size, mono) = match c.font() {
            Some(f) => (c.size(), is_mono(f.name())),
            None => (c.size(), false),
        };
        out.push(RawChar {
            ch,
            x,
            w,
            size,
            mono,
            link,
        });
    }
    (out, garbled)
}

fn is_mono(font_name: &str) -> bool {
    let name = font_name
        .get(SUBSET_PREFIX_LEN..)
        .unwrap_or(font_name)
        .to_ascii_lowercase();
    MONO_MARKS.iter().any(|m| name.contains(m))
}

fn collect_links(page: &mupdf::Page) -> Result<Vec<PageLink>, String> {
    let mut out = Vec::new();
    for link in page.links().map_err(|e| format!("links: {e}"))? {
        let b = &link.bounds;
        let kind = match &link.dest {
            Some(dest) => {
                let top = match dest.kind {
                    mupdf::destination::DestinationKind::XYZ { top, .. }
                    | mupdf::destination::DestinationKind::FitH { top } => top,
                    _ => None,
                };
                LinkKind::Goto {
                    page: dest.loc.page_number,
                    y: top,
                }
            }
            None => LinkKind::Uri(link.uri.clone()),
        };
        out.push(PageLink {
            rect: (b.x0, b.y0, b.x1, b.y1),
            kind,
        });
    }
    Ok(out)
}

/// 渲染任意 pixmap 为 PNG 字节（嵌入图 / 图形区域共用出口）。
pub(crate) fn render_png(pixmap: &mupdf::Pixmap) -> Result<Vec<u8>, String> {
    let mut buf = std::io::Cursor::new(Vec::new());
    pixmap
        .write_to(&mut buf, mupdf::pixmap::ImageFormat::PNG)
        .map_err(|e| format!("png encode: {e}"))?;
    Ok(buf.into_inner())
}
