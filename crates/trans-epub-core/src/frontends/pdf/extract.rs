//! 引擎提取：mupdf 结构化文本 → 页面中间模型。
//! 逐字符（origin/size/font）+ 行组装 + 链接（URI/GoTo）+ 嵌入图重渲染。
//! 单页失败由调用方记 warning 跳页（义务 5）。

use trans_epub_contract::error::BuildError;

use super::{LinkKind, PageLink, RawChar, RawImage, RawLine, RawPage};

/// 子集字体前缀（如 `AAAAAA+Consolas`）。
const SUBSET_PREFIX_LEN: usize = 7;

/// 等宽字体名标记（剥子集前缀 + 小写后包含判定）。
const MONO_MARKS: [&str; 6] = ["mono", "courier", "consol", "cascadia", "menlo", "fixed"];

/// 粗体字体名标记（同判定法；semibold 含 bold 子串天然命中）。
const BOLD_MARKS: [&str; 3] = ["bold", "heavy", "black"];

/// 提取产物：(页面, 失败页号, 乱码剔除计数, diag 行)。
pub(crate) type Extracted = (Vec<RawPage>, Vec<u32>, u32, Vec<String>);

pub(crate) fn pages(doc: &mupdf::Document) -> Result<Extracted, BuildError> {
    let count = doc
        .page_count()
        .map_err(|e| BuildError::Source(format!("pdf page count failed: {e}")))?;
    let mut out = Vec::new();
    let mut failed = Vec::new();
    let mut garbled = 0u32;
    let mut suppressed: Vec<String> = Vec::new();
    for i in 0..count {
        match page_of(doc, i) {
            Ok((p, g, mut lines)) => {
                out.push(p);
                garbled += g;
                suppressed.append(&mut lines);
            }
            Err(e) => {
                let _ = e; // 细节进 warning 汇总（mod.rs 统一报 PageExtractFailed）
                failed.push(i as u32);
            }
        }
    }
    Ok((out, failed, garbled, suppressed))
}

/// 乱码字形（剔除制口径，10-contracts「乱码防线」）：U+FFFD 与私用区——
/// 源缺 ToUnicode 的豆腐块，读者无法可读，提取层剔除并计数。
fn is_garbled(ch: char) -> bool {
    ch == '\u{FFFD}' || matches!(ch as u32, 0xE000..=0xF8FF)
}

/// 近全浅色像素的通道下限（≥ 判浅）：192 = 亮度带 6 分界（与 graphics
/// 判据①的浅带口径同源）。
pub(crate) const LIGHT_PIX: u8 = 192;
/// 近全浅色判定占比：≥0.95 的像素是浅色 → 装饰底图（SA 渐变卡底
/// 实测全格 ≥192；照片式内容必有相当比例深像素）。
const LIGHT_RATIO: f32 = 0.95;

/// 近全浅色判定（纯函数）：RGB（n≥3 取前三通道，灰度取首通道）min-channel
/// ≥ [`LIGHT_PIX`] 的像素占比 ≥ [`LIGHT_RATIO`]。
fn near_uniform_light(samples: &[u8], n: usize, total: usize) -> bool {
    let ch = n.min(3);
    if ch == 0 || total == 0 {
        return false;
    }
    let light = samples
        .chunks(n)
        .filter(|px| px.len() >= ch && (0..ch).all(|k| px[k] >= LIGHT_PIX))
        .count();
    (light as f32) / (total as f32) >= LIGHT_RATIO
}

fn page_of(doc: &mupdf::Document, index: i32) -> Result<(RawPage, u32, Vec<String>), String> {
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
    let mut suppressed: Vec<String> = Vec::new();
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
                        // 近全浅色图像块降级（10-contracts「区域与正文互斥」
                        // ④）：装饰底图（SA 类 alpha 渐变卡底）不提资产、
                        // 矩形不进掩膜——卡上矢量发丝线内容正常成区域截图
                        let (w, h, n) = (pm.width(), pm.height(), pm.n() as usize);
                        let samples = pm.samples();
                        let total = (w as usize) * (h as usize);
                        if total > 0 && near_uniform_light(samples, n, total) {
                            suppressed.push(format!(
                                "pdf p{index} img-suppress ({:.0},{:.0},{:.0},{:.0}) 近全浅色装饰底图不提资产",
                                b.x0, b.y0, b.x1, b.y1
                            ));
                        } else if let Ok(data) = render_png(&pm) {
                            images.push(RawImage {
                                x0: b.x0,
                                y0: b.y0,
                                x1: b.x1,
                                y1: b.y1,
                                data,
                                core: (b.x0, b.y0, b.x1, b.y1),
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
            noise: Vec::new(),
        },
        garbled,
        suppressed,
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
        let (size, mono, bold) = match c.font() {
            Some(f) => (
                c.size(),
                is_mono(f.name()),
                is_bold(f.name()) || f.is_bold(),
            ),
            None => (c.size(), false, false),
        };
        out.push(RawChar {
            ch,
            x,
            w,
            size,
            mono,
            bold,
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

/// 粗体字体名标记（剥子集前缀 + 小写后包含判定）——兜底
/// `Font::is_bold`（个别内嵌子集不带 style 标志时靠它）。
fn is_bold(font_name: &str) -> bool {
    let name = font_name
        .get(SUBSET_PREFIX_LEN..)
        .unwrap_or(font_name)
        .to_ascii_lowercase();
    BOLD_MARKS.iter().any(|m| name.contains(m))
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

#[cfg(test)]
mod tests {
    use super::{LIGHT_PIX, near_uniform_light};

    #[test]
    fn near_uniform_light_gates_asset_extraction() {
        // 全白 → 装饰底图（SA 渐变卡底签名）；
        // 恰 5% 深像素压线过（>=0.95）、6% 深像素挡下——照片式内容保留
        let n = 3usize;
        let total = 100usize;
        let mut samples = vec![255u8; total * n];
        assert!(near_uniform_light(&samples, n, total));
        for px in samples.chunks_mut(n).take(5) {
            px[0] = 10;
        }
        assert!(near_uniform_light(&samples, n, total), "恰 5% 深 → 过");
        samples[5 * n] = 10;
        assert!(!near_uniform_light(&samples, n, total), "6% 深 → 拦");
        // 灰度（n=1）同口径；LIGHT_PIX 之下算深
        let gray = vec![LIGHT_PIX; 10];
        assert!(near_uniform_light(&gray, 1, 10));
        let gray_dark = vec![LIGHT_PIX - 1; 10];
        assert!(!near_uniform_light(&gray_dark, 1, 10));
    }
}
