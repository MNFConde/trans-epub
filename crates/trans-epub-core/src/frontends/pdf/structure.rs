//! 结构重建（纯函数）：XY-cut 阅读顺序、字号相对聚类标题、等宽聚类代码块、
//! 段落分组。阈值口径 10-contracts.md「pdf 前端」，全部钉死；
//! 浮点比较一律 `total_cmp`，计数用 BTreeMap——同输入同输出。

use trans_epub_contract::frontend::DiagSink;

use super::restore::LineText;
use super::{RawLine, RawPage};

/// 纵向（分栏）切割最小 x 间隙（pt）。
const COL_GAP: f32 = 10.0;
/// 标题候选：字号 ≥ 正文 × 1.08 且为短单行。
const HEAD_FACTOR: f32 = 1.08;
/// 标题文本长度上限（字符数）。
const HEAD_MAX_CHARS: usize = 120;
/// 粗体层标题文本长度上限（字符数）——机翻书小节标题短，长粗体行多为强调段。
const BOLD_HEAD_MAX_CHARS: usize = 60;
/// 粗体层上行距倍数（× 段落延续阈）：标题上方是节间空档而非段间距。
const BOLD_HEAD_GAP_FACTOR: f32 = 2.0;
/// 粗体层标题链上限（行数）：两行标题合并，再长是目录/书名页的粗体行列。
const BOLD_HEAD_MAX_LINES: usize = 2;
/// 题注前缀（后接可选空白 + 数字）——粗体题注不是标题。
const CAPTION_PREFIXES: [&str; 5] = ["Figure", "Table", "Fig.", "图", "表"];
/// 段落延续：与前行的盒间隙 ≤ 正文 × 0.6。
const PARA_FACTOR: f32 = 0.6;

/// 全文档统计：正文字号 = 按字符数加权的 0.1pt 档众数。
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub struct DocStats {
    pub body_size: f32,
}

pub(crate) fn doc_stats(pages: &[RawPage]) -> DocStats {
    let mut hist: std::collections::BTreeMap<i32, u32> = std::collections::BTreeMap::new();
    for page in pages {
        for line in &page.lines {
            for c in &line.chars {
                // 退化字号（≤0）不参与统计
                if c.size > 0.0 {
                    *hist.entry((c.size * 10.0).round() as i32).or_insert(0) += 1;
                }
            }
        }
    }
    let body = hist
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))) // 并列取较小字号（确定性）
        .map_or(10.0, |(k, _)| k as f32 / 10.0);
    DocStats { body_size: body }
}

/// 行主导字号（行内字符 0.1pt 档众数；并列取较小值）。
fn line_size(line: &RawLine) -> f32 {
    let mut hist: std::collections::BTreeMap<i32, u32> = std::collections::BTreeMap::new();
    for c in &line.chars {
        *hist.entry((c.size * 10.0).round() as i32).or_insert(0) += 1;
    }
    hist.into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map_or(0.0, |(k, _)| k as f32 / 10.0)
}

pub(crate) fn line_mono(line: &RawLine) -> bool {
    !line.chars.is_empty() && line.chars.iter().all(|c| c.mono)
}

/// 全粗体行：非空白字符全部粗体（且至少一个）。
fn line_bold(line: &RawLine) -> bool {
    let mut any = false;
    for c in &line.chars {
        if c.ch.is_whitespace() {
            continue;
        }
        if !c.bold {
            return false;
        }
        any = true;
    }
    any
}

/// 题注：图/表/Figure/Table/Fig. + 可选空白 + 数字开头。
fn is_caption(text: &str) -> bool {
    let t = text.trim_start();
    CAPTION_PREFIXES.iter().any(|p| {
        t.strip_prefix(p)
            .is_some_and(|rest| rest.trim_start().starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// 页内切片：章节切分后的一页内容（行/图都是页字段的借用 +
/// 图用页 images 下标回指）。
#[doc(hidden)]
pub struct PageSlice<'a> {
    pub lines: Vec<&'a RawLine>,
    /// (page.images 下标, rect)。
    pub images: Vec<(usize, (f32, f32, f32, f32))>,
}

/// 阅读顺序原子。
#[derive(Debug, Clone)]
#[doc(hidden)]
pub enum Item<'a> {
    Line(&'a RawLine),
    /// slice.images 下标。
    Image(usize),
}

impl Item<'_> {
    fn rect<'a>(&self, slice: &PageSlice<'a>) -> (f32, f32, f32, f32) {
        match self {
            Item::Line(l) => {
                let x0 = l.chars.first().map_or(0.0, |c| c.x);
                let x1 = l.chars.last().map_or(0.0, |c| c.x + c.w);
                let top = l.chars.iter().map(|c| c.size).fold(0.0_f32, f32::max);
                (x0, l.y - top, x1, l.y)
            }
            Item::Image(i) => slice.images[*i].1,
        }
    }
}

/// 单页切片阅读顺序：XY-cut（先纵后横交替递归，取最大不跨越间隙），
/// 叶层按 (y, x) 排序。
#[doc(hidden)]
pub fn order_slice<'a>(slice: &PageSlice<'a>, stats: &DocStats) -> Vec<Item<'a>> {
    let mut items: Vec<Item<'a>> = slice.lines.iter().map(|l| Item::Line(l)).collect();
    items.extend((0..slice.images.len()).map(Item::Image));
    if items.len() <= 1 {
        return items;
    }
    xycut(items, slice, stats.body_size * 1.2)
}

fn xycut<'a>(items: Vec<Item<'a>>, slice: &PageSlice<'a>, row_gap: f32) -> Vec<Item<'a>> {
    if let Some((left, right)) = try_split(&items, slice, true, COL_GAP) {
        let mut out = xycut(left, slice, row_gap);
        out.extend(xycut(right, slice, row_gap));
        return out;
    }
    if let Some((top, bottom)) = try_split(&items, slice, false, row_gap) {
        let mut out = xycut(top, slice, row_gap);
        out.extend(xycut(bottom, slice, row_gap));
        return out;
    }
    let mut keyed: Vec<((f32, f32), Item<'a>)> = items
        .into_iter()
        .map(|it| {
            let r = it.rect(slice);
            ((r.1, r.0), it)
        })
        .collect();
    keyed.sort_by(|a, b| a.0.0.total_cmp(&b.0.0).then(a.0.1.total_cmp(&b.0.1)));
    keyed.into_iter().map(|(_, it)| it).collect()
}

/// 在 `vertical` 轴上找最大不跨越间隙（≥ min_gap）切成两半；
/// 找不到返回 None。间隙按 (大小降序, 位置升序) 取最优——确定性。
fn try_split<'a>(
    items: &[Item<'a>],
    slice: &PageSlice<'a>,
    vertical: bool,
    min_gap: f32,
) -> Option<(Vec<Item<'a>>, Vec<Item<'a>>)> {
    let axis = |r: (f32, f32, f32, f32)| if vertical { (r.0, r.2) } else { (r.1, r.3) };
    let rects: Vec<(f32, f32)> = items.iter().map(|it| axis(it.rect(slice))).collect();
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&i, &j| {
        rects[i]
            .0
            .total_cmp(&rects[j].0)
            .then(rects[i].1.total_cmp(&rects[j].1))
    });
    let mut best: Option<(f32, f32)> = None; // (split 坐标, gap)
    for w in order.windows(2) {
        let (a, b) = (rects[*w.first()?], rects[*w.last()?]);
        let gap = b.0 - a.1;
        if gap < min_gap {
            continue;
        }
        let split = (a.1 + b.0) / 2.0;
        // 有条目跨越此间隙（如横跨双栏的标题）则不可切
        if rects.iter().any(|&(lo, hi)| lo < split && hi > split) {
            continue;
        }
        if best.is_none_or(|(_, g)| gap > g) {
            best = Some((split, gap));
        }
    }
    let split = best?.0;
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for it in items {
        if axis(it.rect(slice)).0 < split {
            left.push(it.clone());
        } else {
            right.push(it.clone());
        }
    }
    Some((left, right))
}

/// 章内语义流（已定序）。
pub(crate) enum Flow {
    Heading {
        level: u8,
        text: LineText,
        page: u32,
        y: f32,
    },
    Para(LineText),
    Code(String),
    /// 全局页号 + 页 images 下标 + 印刷尺寸（pt 取整，1pt=1px 写进
    /// width/height 属性——阅读器先按原书尺寸占位防回流跳动）。
    /// 嵌入图 / 表格截图 / 矢量截图统一走图。
    Image {
        page: u32,
        index: usize,
        w: u32,
        h: u32,
    },
}

/// 标题字号档：候选字号（0.1pt 桶）→ h 级别（1..=3）；粗体层级别 = 字号档数 + 1（封顶 3）。
pub(crate) struct HeadLevels {
    levels: std::collections::BTreeMap<i32, u8>,
    /// 全部候选档 (0.1pt 桶, 行数)，从大到小——diag 档位表用。
    candidates: Vec<(i32, u32)>,
    /// 每档首个样本文本（≤30 字符）——diag 档位表用。
    samples: std::collections::BTreeMap<i32, String>,
}

impl HeadLevels {
    /// 全文档收集标题候选（字号 ≥ 正文×1.08 的短非等宽行），
    /// 候选字号从大到小映射 h1/h2/h3。
    pub(crate) fn collect(pages: &[RawPage], stats: &DocStats) -> HeadLevels {
        let mut candidates: std::collections::BTreeMap<i32, u32> =
            std::collections::BTreeMap::new();
        let mut samples: std::collections::BTreeMap<i32, String> =
            std::collections::BTreeMap::new();
        for page in pages {
            for line in &page.lines {
                if line_mono(line) {
                    continue;
                }
                let size = line_size(line);
                if size >= stats.body_size * HEAD_FACTOR && line.chars.len() <= HEAD_MAX_CHARS {
                    let bucket = (size * 10.0).round() as i32;
                    *candidates.entry(bucket).or_insert(0) += 1;
                    samples.entry(bucket).or_insert_with(|| {
                        super::restore::line_text(&line.chars)
                            .text
                            .chars()
                            .take(30)
                            .collect()
                    });
                }
            }
        }
        let mut candidates: Vec<(i32, u32)> = candidates.into_iter().collect();
        candidates.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
        let mut levels = std::collections::BTreeMap::new();
        for (i, (size, _)) in candidates.iter().take(3).enumerate() {
            levels.insert(*size, i as u8 + 1);
        }
        HeadLevels {
            levels,
            candidates,
            samples,
        }
    }

    /// diag 档位表：`tiers 20.0→h1×12 "…" … 11.6→dropped×88 "…"`（dropped 档带样本）。
    pub(crate) fn describe(&self) -> String {
        let mut s = String::from("tiers");
        for (size, n) in &self.candidates {
            match self.levels.get(size) {
                Some(l) => s.push_str(&format!(" {:.1}→h{l}×{n}", *size as f32 / 10.0)),
                None => s.push_str(&format!(
                    " {:.1}→dropped×{n} \"{}\"",
                    *size as f32 / 10.0,
                    self.samples.get(size).map_or("", String::as_str)
                )),
            }
        }
        s
    }

    fn level_of(&self, size: f32) -> Option<u8> {
        self.levels.get(&((size * 10.0).round() as i32)).copied()
    }

    /// 粗体层级别：排在全部字号档之下，封顶 h3。
    fn bold_level(&self) -> u8 {
        (self.levels.len() as u8 + 1).min(3)
    }
}

/// 粗体层标题判定（10-contracts 结构重建「粗体层」）：字号档之外的粗体
/// 独立短行——非等宽 ∧ 全粗体 ∧ ≤60 字符 ∧ 非题注前缀 ∧ 非目录条目（行尾
/// 页码/罗马数字）∧ 上行距 > 2×段落延续阈（或前一行是同链首行——链上限
/// 2 行）。不看下行距：机翻重排把标题框紧贴甚至叠进下一段是常态（Go 实测
/// 标题 bbox 底 404.2 > 下一行 bbox 顶 402.3），OSTEP 12pt 子标题同形。
/// `prev` = 本片阅读序上一文本行（图之后为 None）。
fn bold_head_level(
    line: &RawLine,
    text: &str,
    prev: Option<&RawLine>,
    chain_open: bool,
    stats: &DocStats,
    heads: &HeadLevels,
) -> Option<u8> {
    if !line_bold(line)
        || line.chars.len() > BOLD_HEAD_MAX_CHARS
        || is_caption(text)
        || ends_with_page_ref(text)
    {
        return None;
    }
    let size = line_size(line);
    let gap = BOLD_HEAD_GAP_FACTOR * PARA_FACTOR * stats.body_size;
    let above_ok = chain_open || prev.is_none_or(|p| (line.y - size) - p.y > gap);
    above_ok.then_some(heads.bold_level())
}

/// 目录条目签名：行尾是页码（纯数字）或罗马数字页码——粗体层不收
///（SA 目录页整页粗体 12pt 曾被串成标题链）。
fn ends_with_page_ref(text: &str) -> bool {
    let last = text
        .trim_end()
        .rsplit(|c: char| c.is_whitespace() || c == '.' || c == '…')
        .next()
        .unwrap_or("");
    !last.is_empty()
        && (last.chars().all(|c| c.is_ascii_digit())
            || last.chars().all(|c| "ivxlcdmIVXLCDM".contains(c)))
}

/// 章 = 页序切片流（每片带其全局页号）。产出语义流；
/// 段落跨页延续只看字号同档（页界无视觉间隙可用）。
pub(crate) fn flows_of_chapter<'a>(
    slices: &[(u32, PageSlice<'a>)],
    stats: &DocStats,
    heads: &HeadLevels,
    diag: Option<&DiagSink>,
) -> Vec<Flow> {
    let mut flows: Vec<Flow> = Vec::new();
    let mut para = ParaAcc::default();
    let mut head: Option<HeadAcc> = None;
    let mut code: Vec<String> = Vec::new();
    for &(page_index, ref slice) in slices {
        let items = order_slice(slice, stats);
        // 粗体层行距判定用的阅读序上一文本行（图之后清空：图本身就是空档）
        let mut prev_line: Option<&RawLine> = None;
        for item in &items {
            match item {
                Item::Image(i) => {
                    flush_head(&mut flows, &mut head);
                    flush_para(&mut flows, &mut para);
                    flush_code(&mut flows, &mut code);
                    let (index, rect) = slice.images[*i];
                    let w = (rect.2 - rect.0).round().max(1.0) as u32;
                    let h = (rect.3 - rect.1).round().max(1.0) as u32;
                    flows.push(Flow::Image {
                        page: page_index,
                        index,
                        w,
                        h,
                    });
                    prev_line = None;
                }
                Item::Line(line) => {
                    let text = super::restore::line_text(&line.chars);
                    let size = line_size(line);
                    if line_mono(line) {
                        flush_head(&mut flows, &mut head);
                        flush_para(&mut flows, &mut para);
                        code.push(text.text);
                        prev_line = Some(*line);
                        continue;
                    }
                    flush_code(&mut flows, &mut code);
                    let mut via_bold = false;
                    let level = heads.level_of(size).or_else(|| {
                        // 链未满的粗体标题可直接续行（两行标题），满了就得靠上行距另起
                        let chain_open = head.as_ref().is_some_and(|h| {
                            h.level == heads.bold_level() && h.lines.len() < BOLD_HEAD_MAX_LINES
                        });
                        let lv =
                            bold_head_level(line, &text.text, prev_line, chain_open, stats, heads);
                        via_bold = lv.is_some();
                        lv
                    });
                    prev_line = Some(*line);
                    if let Some(level) = level {
                        if via_bold {
                            if let Some(d) = diag {
                                let head_text: String = text.text.chars().take(24).collect();
                                d(&format!(
                                    "pdf p{page_index} heading-bold h{level} y={:.0} \"{head_text}\"",
                                    line.y
                                ));
                            }
                        }
                        flush_para(&mut flows, &mut para);
                        match &mut head {
                            // 同级续行；粗体链满两行后另起新标题（目录页粗体列不串链）
                            Some(h)
                                if h.level == level
                                    && !(via_bold && h.lines.len() >= BOLD_HEAD_MAX_LINES) =>
                            {
                                h.lines.push(text)
                            }
                            Some(_) => {
                                flush_head(&mut flows, &mut head);
                                head = Some(HeadAcc {
                                    level,
                                    lines: vec![text],
                                    page: page_index,
                                    y: line.y,
                                });
                            }
                            None => {
                                head = Some(HeadAcc {
                                    level,
                                    lines: vec![text],
                                    page: page_index,
                                    y: line.y,
                                });
                            }
                        }
                        continue;
                    }
                    flush_head(&mut flows, &mut head);
                    let is_cont = para_continues(&para, size, page_index, line.y, stats);
                    if is_cont {
                        para.lines.push(text);
                    } else {
                        flush_para(&mut flows, &mut para);
                        para.lines.push(text);
                        para.size = Some(size);
                    }
                    para.page = Some(page_index);
                    para.last_y = Some(line.y);
                }
            }
        }
    }
    flush_head(&mut flows, &mut head);
    flush_para(&mut flows, &mut para);
    flush_code(&mut flows, &mut code);
    flows
}

struct HeadAcc {
    level: u8,
    lines: Vec<LineText>,
    page: u32,
    y: f32,
}

#[derive(Default)]
struct ParaAcc {
    size: Option<f32>,
    page: Option<u32>,
    last_y: Option<f32>,
    lines: Vec<LineText>,
}

/// 段落延续判定：字号同档，且同页时盒间隙（当前行顶 − 上行基线）
/// ≤ 0.6×正文；跨页无视觉间隙可用，字号同档即延续。
fn para_continues(
    para: &ParaAcc,
    size: f32,
    page_index: u32,
    line_y: f32,
    stats: &DocStats,
) -> bool {
    let size_ok = para.size.is_some_and(|ps| same_bucket(ps, size));
    let gap_ok = match para.page {
        Some(p) if p == page_index => para
            .last_y
            .is_some_and(|ly| (line_y - size) - ly <= PARA_FACTOR * stats.body_size),
        _ => true,
    };
    size_ok && gap_ok
}

fn same_bucket(a: f32, b: f32) -> bool {
    (a * 10.0).round() as i32 == (b * 10.0).round() as i32
}

fn flush_head(flows: &mut Vec<Flow>, head: &mut Option<HeadAcc>) {
    let Some(h) = head.take() else { return };
    flows.push(Flow::Heading {
        level: h.level,
        text: super::restore::join_lines(h.lines),
        page: h.page,
        y: h.y,
    });
}

fn flush_para(flows: &mut Vec<Flow>, para: &mut ParaAcc) {
    if para.lines.is_empty() {
        return;
    }
    let lines = std::mem::take(&mut para.lines);
    flows.push(Flow::Para(super::restore::join_lines(lines)));
    para.size = None;
    para.last_y = None;
    para.page = None;
}

fn flush_code(flows: &mut Vec<Flow>, code: &mut Vec<String>) {
    if code.is_empty() {
        return;
    }
    let lines = std::mem::take(code);
    flows.push(Flow::Code(lines.join("\n")));
}

#[cfg(test)]
mod tests {
    use super::super::{RawChar, RawLine, RawPage};
    use super::*;

    fn line(y: f32, size: f32, text: &str) -> RawLine {
        let mut x = 10.0;
        let chars = text
            .chars()
            .map(|ch| {
                let c = RawChar {
                    ch,
                    x,
                    w: 5.0,
                    size,
                    mono: false,
                    bold: false,
                    link: None,
                };
                x += 5.0;
                c
            })
            .collect();
        RawLine { y, chars }
    }

    #[test]
    fn consecutive_same_level_headings_merge_into_one() {
        let page = RawPage {
            width: 500.0,
            height: 800.0,
            lines: vec![
                line(100.0, 20.0, "Multi"),
                line(124.0, 20.0, "line title"),
                line(220.0, 10.5, "Body text stays a paragraph."),
            ],
            images: vec![],
            links: vec![],
            noise: vec![],
        };
        let pages = vec![page];
        let stats = doc_stats(&pages);
        let heads = HeadLevels::collect(&pages, &stats);
        let slices = vec![(
            0u32,
            PageSlice {
                lines: pages[0].lines.iter().collect(),
                images: vec![],
            },
        )];

        let flows = flows_of_chapter(&slices, &stats, &heads, None);
        let heading = flows.iter().find_map(|f| match f {
            Flow::Heading { level, text, .. } => Some((*level, text.text.clone())),
            _ => None,
        });
        let heading =
            heading.unwrap_or_else(|| panic!("应产出合并后的标题，实际 {} 个 flow", flows.len()));
        assert_eq!(heading.0, 1, "20pt 唯一候选字号 → h1");
        assert_eq!(heading.1, "Multi line title", "同级标题行以空格合并");
    }

    fn bold_line(y: f32, size: f32, text: &str) -> RawLine {
        let mut l = line(y, size, text);
        for c in &mut l.chars {
            c.bold = true;
        }
        l
    }

    /// 单页单片：返回 (标题 (级别, 文本) 列表, 段落文本列表)。
    fn headings_and_paras(lines: Vec<RawLine>) -> (Vec<(u8, String)>, Vec<String>) {
        let pages = vec![RawPage {
            width: 500.0,
            height: 800.0,
            lines,
            images: vec![],
            links: vec![],
            noise: vec![],
        }];
        let stats = doc_stats(&pages);
        let heads = HeadLevels::collect(&pages, &stats);
        let slices = vec![(
            0u32,
            PageSlice {
                lines: pages[0].lines.iter().collect(),
                images: vec![],
            },
        )];
        let flows = flows_of_chapter(&slices, &stats, &heads, None);
        let mut hs = Vec::new();
        let mut ps = Vec::new();
        for f in flows {
            match f {
                Flow::Heading { level, text, .. } => hs.push((level, text.text)),
                Flow::Para(t) => ps.push(t.text),
                _ => {}
            }
        }
        (hs, ps)
    }

    // 粗体层（10-contracts 结构重建「粗体层」）：正文 10.5pt 加权众数，
    // 20pt 章题是唯一字号档 → 粗体同号独立短行 = 字号档数 1 + 1 = h2
    fn body(y: f32) -> RawLine {
        line(y, 10.5, "Body text line keeps the paragraph flowing on.")
    }

    #[test]
    fn bold_same_size_standalone_line_is_heading_below_size_tiers() {
        // 上行距 (210-10.5)-175 = 24.5 > 6.3、下行距 (240-10.5)-210 = 19.5 > 6.3
        let (hs, _) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(160.0),
            body(175.0),
            bold_line(210.0, 10.5, "Deadlock"),
            body(240.0),
            body(255.0),
        ]);
        assert_eq!(
            hs,
            vec![(1, "Chapter".into()), (2, "Deadlock".into())],
            "{hs:?}"
        );
    }

    #[test]
    fn bold_line_at_normal_leading_is_not_heading() {
        // 定义项/强调行：上方 (205-10.5)-190 = 4.5 ≤ 12.6 是正常行距 → 段落
        //（不看下行距：机翻把标题叠进下一段是常态，下行距不可用）
        let (hs, ps) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(175.0),
            body(190.0),
            bold_line(205.0, 10.5, "NOTE"),
            body(220.0),
        ]);
        assert_eq!(hs.len(), 1, "只有章题是标题: {hs:?}");
        assert!(ps.iter().any(|p| p.contains("NOTE")), "{ps:?}");
    }

    #[test]
    fn bold_toc_entries_do_not_become_headings() {
        // 目录页：粗体条目行尾是页码/罗马数字 → 不收；"Contents" 本身无页码、
        // 上方空档够 → 仍是标题（允许：目录标题本就是标题）
        let (hs, _) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(150.0),
            bold_line(200.0, 10.5, "Contents"),
            bold_line(215.0, 10.5, "Preface xi"),
            bold_line(230.0, 10.5, "1: Introduction 1"),
            bold_line(245.0, 10.5, "2: A Whirlwind Tour 33"),
        ]);
        assert_eq!(
            hs,
            vec![(1, "Chapter".into()), (2, "Contents".into())],
            "{hs:?}"
        );
    }

    #[test]
    fn bold_chain_caps_at_two_lines() {
        // 三行连续粗体：前两行成一个两行标题，第三行链已满、上方是正常行距 → 段落
        let (hs, ps) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(175.0),
            bold_line(210.0, 10.5, "Alpha"),
            bold_line(225.0, 10.5, "Beta"),
            bold_line(240.0, 10.5, "Gamma"),
            body(270.0),
        ]);
        assert_eq!(hs.last(), Some(&(2, "Alpha Beta".to_string())), "{hs:?}");
        assert!(ps.iter().any(|p| p.starts_with("Gamma")), "{ps:?}");
    }

    #[test]
    fn bold_caption_prefix_is_not_heading() {
        for cap in [
            "图 1-1 时序问题导致死锁",
            "Figure 4.1: Loading",
            "Table 2 Rows",
        ] {
            let (hs, _) = headings_and_paras(vec![
                line(100.0, 20.0, "Chapter"),
                body(175.0),
                bold_line(210.0, 10.5, cap),
                body(240.0),
            ]);
            assert_eq!(hs.len(), 1, "粗体题注不是标题: {cap} → {hs:?}");
        }
    }

    #[test]
    fn bold_mono_line_stays_code() {
        let mut code = bold_line(210.0, 10.5, "return true");
        for c in &mut code.chars {
            c.mono = true;
        }
        let (hs, _) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(175.0),
            code,
            body(240.0),
        ]);
        assert_eq!(hs.len(), 1, "等宽粗体是代码: {hs:?}");
    }

    #[test]
    fn consecutive_bold_lines_merge_into_one_heading() {
        // 两行粗体标题正常行距相连：首行下行距不足靠"下一行亦粗体"放行，
        // 次行上行距不足靠"前一行已在粗体标题"放行 → 合并为一个 h2
        let (hs, _) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            body(175.0),
            bold_line(210.0, 10.5, "Determining"),
            bold_line(225.0, 10.5, "Concurrency Safety"),
            body(255.0),
        ]);
        assert_eq!(
            hs,
            vec![
                (1, "Chapter".into()),
                (2, "Determining Concurrency Safety".into())
            ],
            "{hs:?}"
        );
    }

    #[test]
    fn bold_level_caps_at_h3_under_three_size_tiers() {
        let (hs, _) = headings_and_paras(vec![
            line(100.0, 20.0, "Chapter"),
            line(140.0, 14.0, "Section"),
            line(170.0, 11.5, "Subsection"),
            body(200.0),
            bold_line(230.0, 10.5, "Bold head"),
            body(260.0),
        ]);
        assert_eq!(hs.last().map(|h| h.0), Some(3), "三档之下封顶 h3: {hs:?}");
    }
}
