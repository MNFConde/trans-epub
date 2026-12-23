//! 噪音剔除（纯函数）：页眉/页脚/页码跨页重复模式检测。
//! 口径 10-contracts.md「pdf 前端」：±8% 页高外沿带内、规范化文本跨页
//! 出现 ≥ max(3, 60% 页数) 判噪音（全书/章界桶两路）；第三路**位置系列**：
//! 全书同奇偶页同带的最外沿短行组按 y 档计数，不比文本（节级页脚文案随
//! 节变）。总页数 < 3 不启用。

use std::collections::BTreeMap;

use trans_epub_contract::frontend::DiagSink;

use super::{RawLine, RawPage};

/// 顶部带：基线 y < 页高 8%。
const TOP_BAND: f32 = 0.08;
/// 底部带：基线 y > 页高 92%。
const BOTTOM_BAND: f32 = 0.92;
/// 位置系列：最外沿行组的并列容差（页高占比）。
const SERIES_TIE: f32 = 0.01;
/// 位置系列：y 档宽度（页高占比）——机翻书页脚 y 实测抖动 ±3pt。
const SERIES_BUCKET: f32 = 0.02;
/// 位置系列：候选行宽上限（页宽占比）——满宽正文/长脚注不是运行元素。
const SERIES_MAX_WIDTH: f32 = 0.5;
/// 位置系列：候选行组与页内最近其他行的最小间距（行字号倍数）——/// 段末短行与上一行是正常行距，运行元素与正文之间是空档。
const SERIES_GAP_FACTOR: f32 = 1.8;

/// 规范化：数字 → `#`、空白收敛为单空格、去首尾空白。
/// 同型页码（— 3 — / — 4 —）归一为同一模式。
pub(crate) fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    let mut prev_digit = false;
    for c in text.chars() {
        if c.is_whitespace() {
            in_space = !out.is_empty();
            continue;
        }
        if in_space {
            out.push(' ');
            in_space = false;
        }
        // 连续数字折叠为一个 `#`——页码模式跨位数归一（12 与 3 同型）
        if c.is_ascii_digit() {
            if !prev_digit {
                out.push('#');
            }
        } else {
            out.push(c);
        }
        prev_digit = c.is_ascii_digit();
    }
    out
}

fn in_band(line: &RawLine, page: &RawPage) -> bool {
    line.y < TOP_BAND * page.height || line.y > BOTTOM_BAND * page.height
}

/// 位置系列候选：(y 档, 最外沿行组的行下标)；None = 该页该带无候选。
type SeriesCandidate = Option<(i32, Vec<usize>)>;

/// 位置系列候选（某页某带）：最外沿行组的 (y 档, 行下标)；行组含非短行或
/// 与页内最近其他行间距不足（正文伸进带内）则不是候选。
fn series_candidate(page: &RawPage, bottom: bool) -> SeriesCandidate {
    let h = page.height;
    let in_this_band = |l: &RawLine| {
        if bottom {
            l.y > BOTTOM_BAND * h
        } else {
            l.y < TOP_BAND * h
        }
    };
    let extreme = page
        .lines
        .iter()
        .filter(|l| in_this_band(l))
        .map(|l| l.y)
        .reduce(|a, b| if bottom { a.max(b) } else { a.min(b) })?;
    let tie = SERIES_TIE * h;
    let group: Vec<usize> = page
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| in_this_band(l) && (l.y - extreme).abs() <= tie)
        .map(|(i, _)| i)
        .collect();
    let max_width = SERIES_MAX_WIDTH * page.width;
    let mut max_size = 0f32;
    for &i in &group {
        let line = &page.lines[i];
        let (x0, _, x1, _) = super::graphics::line_rect(line);
        if x1 - x0 > max_width {
            return None;
        }
        max_size = line.chars.iter().fold(max_size, |m, c| m.max(c.size));
    }
    let nearest = page
        .lines
        .iter()
        .enumerate()
        .filter(|(i, _)| !group.contains(i))
        .map(|(_, l)| l.y)
        .filter(|&y| if bottom { y < extreme } else { y > extreme })
        .reduce(|a, b| if bottom { a.max(b) } else { a.min(b) });
    if nearest.is_some_and(|y| (extreme - y).abs() < SERIES_GAP_FACTOR * max_size) {
        return None;
    }
    Some(((extreme / (SERIES_BUCKET * h)).round() as i32, group))
}

/// 原地剔除噪音行，返回剔除行数。跨页证据不足（< 3 页 / 次数不够）不动。
/// `chapter_starts` = 顶层书签章起点页（升序去重）：全书口径之外**追加**
/// 章界桶口径（桶内阈值 max(3, 60% 桶页数)）——章级页眉全书占比低，只有
/// 桶内证据能抓到；空桶界 = 全书一桶，行为与旧口径一致。
/// 每剔一行推一条 diag（`pdf p<N> noise-strip "<pattern>" y=<y> via <route>`），
/// warning 仍由调用方汇总一条。
pub(crate) fn strip(
    pages: &mut [RawPage],
    chapter_starts: &[u32],
    diag: Option<&DiagSink>,
) -> usize {
    if pages.len() < 3 {
        return 0;
    }
    let bucket_of = |pi: usize| -> usize {
        chapter_starts
            .iter()
            .filter(|&&s| (s as usize) <= pi)
            .count()
    };
    let n_buckets = bucket_of(pages.len() - 1) + 1;
    let mut bucket_len = vec![0u32; n_buckets];
    for pi in 0..pages.len() {
        bucket_len[bucket_of(pi)] += 1;
    }
    let global_threshold = std::cmp::max(3, (pages.len() * 6).div_ceil(10) as u32);
    let bucket_threshold = |len: u32| -> u32 { std::cmp::max(3, (len * 6).div_ceil(10)) };
    let mut global_counts: BTreeMap<String, u32> = BTreeMap::new();
    let mut bucket_counts: BTreeMap<(usize, String), u32> = BTreeMap::new();
    for (pi, page) in pages.iter().enumerate() {
        for line in &page.lines {
            if in_band(line, page) {
                let text = super::restore::line_text(&line.chars).text;
                if !text.trim().is_empty() {
                    let pattern = normalize(&text);
                    *global_counts.entry(pattern.clone()).or_insert(0) += 1;
                    *bucket_counts.entry((bucket_of(pi), pattern)).or_insert(0) += 1;
                }
            }
        }
    }
    // 模式 → 命中路由（diag 用）；全书证据优先记名，桶证据补位
    let mut noise: BTreeMap<String, String> = global_counts
        .iter()
        .filter(|(_, n)| **n >= global_threshold)
        .map(|(p, n)| (p.clone(), format!("global {n}/{global_threshold}")))
        .collect();
    for ((b, p), n) in &bucket_counts {
        let thr = bucket_threshold(bucket_len[*b]);
        if *n >= thr {
            noise
                .entry(p.clone())
                .or_insert_with(|| format!("bucket {n}/{thr}"));
        }
    }
    // 位置系列（第三路）：全书同奇偶同带最外沿行组按 y 档计页数——文本
    // 两路在扁平书签（桶 ≤5 页、阈值恒落 3 下限）下是在赌桶边界，位置
    // 才是运行元素的稳定签名
    let mut parity_pages = [0u32; 2];
    let mut series_pages: BTreeMap<(usize, bool, i32), u32> = BTreeMap::new();
    let mut candidates: Vec<[SeriesCandidate; 2]> = Vec::with_capacity(pages.len());
    for (pi, page) in pages.iter().enumerate() {
        parity_pages[pi % 2] += 1;
        let cand = [series_candidate(page, false), series_candidate(page, true)];
        for (bi, c) in cand.iter().enumerate() {
            if let Some((yb, _)) = c {
                *series_pages.entry((pi % 2, bi == 1, *yb)).or_insert(0) += 1;
            }
        }
        candidates.push(cand);
    }
    let series_threshold =
        |parity: usize| -> u32 { std::cmp::max(3, (parity_pages[parity] * 6).div_ceil(10)) };
    let mut series_strip: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for (pi, cand) in candidates.iter().enumerate() {
        for (bi, c) in cand.iter().enumerate() {
            if let Some((yb, idxs)) = c {
                let n = series_pages[&(pi % 2, bi == 1, *yb)];
                let thr = series_threshold(pi % 2);
                if n >= thr {
                    for &i in idxs {
                        series_strip.insert((pi, i), format!("series {n}/{thr}"));
                    }
                }
            }
        }
    }
    if noise.is_empty() && series_strip.is_empty() {
        return 0;
    }
    let mut stripped = 0;
    for (pi, page) in pages.iter_mut().enumerate() {
        let (top, bottom) = (TOP_BAND * page.height, BOTTOM_BAND * page.height);
        // 剔而不露：移入 page.noise 供区域检测的差分掩膜继续覆盖（直接删除
        // 会让页脚墨迹与水印碎片在差分网格里合并成更高组件被截成图）
        for (i, line) in std::mem::take(&mut page.lines).into_iter().enumerate() {
            let in_band = line.y < top || line.y > bottom;
            let pattern = normalize(&super::restore::line_text(&line.chars).text);
            let route = if !in_band {
                None
            } else {
                noise
                    .get(&pattern)
                    .or_else(|| series_strip.get(&(pi, i)))
                    .cloned()
            };
            match route {
                Some(route) => {
                    if let Some(d) = diag {
                        d(&format!(
                            "pdf p{pi} noise-strip \"{pattern}\" y={:.0} via {route}",
                            line.y
                        ));
                    }
                    page.noise.push(line);
                    stripped += 1;
                }
                None => page.lines.push(line),
            }
        }
    }
    stripped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontends::pdf::RawChar;

    fn line(y: f32, text: &str) -> RawLine {
        let chars: Vec<RawChar> = text
            .chars()
            .enumerate()
            .map(|(i, c)| RawChar {
                ch: c,
                x: i as f32 * 5.0,
                w: 5.0,
                size: 10.0,
                mono: false,
                bold: false,
                link: None,
            })
            .collect();
        RawLine { y, chars }
    }

    fn page(height: f32, lines: Vec<RawLine>) -> RawPage {
        RawPage {
            width: 595.0,
            height,
            lines,
            images: vec![],
            links: vec![],
            noise: vec![],
        }
    }

    #[test]
    fn normalize_maps_digits_and_collapses_space() {
        assert_eq!(normalize("— 12 —"), "— # —");
        assert_eq!(normalize("  a   b "), "a b");
    }

    #[test]
    fn stripped_lines_move_to_noise_not_deleted() {
        // 剔而不露：被剔行移入 page.noise（差分掩膜仍覆盖，防与水印碎片
        // 合并被截成图），正文行留在 lines
        let mut pages = (0..5)
            .map(|i| {
                page(
                    842.0,
                    vec![
                        line(40.0, "Sample Manual"),
                        line(810.0, &format!("— {i} —")),
                        line(400.0, "Body stays"),
                    ],
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(strip(&mut pages, &[], None), 10);
        for p in &pages {
            assert_eq!(p.lines.len(), 1);
            assert_eq!(p.noise.len(), 2, "页眉+页码入 noise 掩膜列");
            assert_eq!(
                super::super::restore::line_text(&p.lines[0].chars).text,
                "Body stays"
            );
        }
    }

    #[test]
    fn short_doc_never_strips() {
        // 总页数 < 3：带内行再重复也证据不足，不动
        let mut two = vec![
            page(842.0, vec![line(40.0, "Header")]),
            page(842.0, vec![line(40.0, "Header")]),
        ];
        assert_eq!(strip(&mut two, &[], None), 0);
        assert_eq!(two[0].lines.len(), 1);
    }

    #[test]
    fn repeated_header_and_pagenum_stripped() {
        // 5 页，每页页眉 "Sample Manual" + 页码 "— N —"
        let mut pages = (0..5)
            .map(|i| {
                page(
                    842.0,
                    vec![
                        line(40.0, "Sample Manual"),
                        line(810.0, &format!("— {i} —")),
                    ],
                )
            })
            .collect::<Vec<_>>();
        // 正文行放页中，不应被误伤
        for p in pages.iter_mut() {
            p.lines.push(line(400.0, "Body text stays"));
        }
        let stripped = strip(&mut pages, &[], None);
        assert_eq!(stripped, 10); // 5×(页眉+页码)
        for p in &pages {
            assert_eq!(p.lines.len(), 1);
            assert_eq!(
                super::super::restore::line_text(&p.lines[0].chars).text,
                "Body text stays"
            );
        }
    }

    #[test]
    fn below_threshold_pattern_kept() {
        // 只出现 2 次且不在系列位置（y 档不同于其他页的最外沿）的带内行
        //（< max(3, 3)）不剔
        let mut pages = (0..5)
            .map(|i| {
                let lines = if i < 2 {
                    vec![line(55.0, "Rare header"), line(810.0, "— x —")]
                } else {
                    vec![line(40.0, "Common header"), line(810.0, "— x —")]
                };
                page(842.0, lines)
            })
            .collect::<Vec<_>>();
        strip(&mut pages, &[], None);
        let mut rare = 0;
        for p in &pages {
            for l in &p.lines {
                if super::super::restore::line_text(&l.chars).text == "Rare header" {
                    rare += 1;
                }
            }
        }
        assert_eq!(rare, 2);
    }

    fn texts(p: &RawPage) -> Vec<String> {
        p.lines
            .iter()
            .map(|l| super::super::restore::line_text(&l.chars).text)
            .collect()
    }

    #[test]
    fn position_series_strips_alternating_section_footers() {
        // 8 页：偶页章脚 "Chapter One"（4 次 < 全书阈值 5）、奇页节脚文案逐页
        // 不同（各 1 次）——文本两路都不达线；同奇偶同带最外沿同档各 4 页
        // ≥ max(3, ceil(2.4))=3 → 位置系列全剔，页中正文不动
        let mut pages = (0..8)
            .map(|i| {
                let foot = if i % 2 == 0 {
                    "Chapter One".to_string()
                } else {
                    format!("Section {}", (b'A' + (i / 2) as u8) as char)
                };
                page(842.0, vec![line(400.0, "Body stays"), line(810.0, &foot)])
            })
            .collect::<Vec<_>>();
        let stripped = strip(&mut pages, &[], None);
        assert_eq!(stripped, 8, "{stripped}");
        for p in &pages {
            assert_eq!(texts(p), ["Body stays".to_string()], "{:?}", texts(p));
        }
    }

    #[test]
    fn position_series_spares_wide_extreme_lines() {
        // 带内最外沿是满宽行（> 50% 页宽，文案逐页不同）：正文伸进带内，
        // 不是运行元素候选
        let mut pages = (0..6)
            .map(|i| {
                let wide = format!("{} page {}", "x".repeat(60), (b'a' + i as u8) as char);
                page(842.0, vec![line(400.0, "Body stays"), line(810.0, &wide)])
            })
            .collect::<Vec<_>>();
        assert_eq!(strip(&mut pages, &[], None), 0);
    }

    #[test]
    fn position_series_requires_gap_from_body() {
        // 最外沿短行上方 15pt 紧贴一行（正常行距 < 2×10）→ 段末短行不剔；
        // 上方行推远到 30pt → 运行元素，剔
        fn book(gap: f32) -> Vec<RawPage> {
            (0..6)
                .map(|i| {
                    let c = (b'a' + i as u8) as char;
                    page(
                        842.0,
                        vec![
                            line(400.0, "Body stays"),
                            line(810.0 - gap, &format!("{} tail {c}", "y".repeat(60))),
                            line(810.0, &format!("end {c}")),
                        ],
                    )
                })
                .collect()
        }
        let mut tight = book(15.0);
        assert_eq!(strip(&mut tight, &[], None), 0, "紧贴正文的段末短行不剔");
        let mut loose = book(30.0);
        assert_eq!(strip(&mut loose, &[], None), 6, "空档之外的短行是运行元素");
    }

    #[test]
    fn position_series_strips_running_heads_in_top_band() {
        // 顶带同理（SA 类节级运行页眉 "a whirlwind tour | 31"：文案随章变、
        // 页码独立成行）：8 页顶部 y=40 两对象（节名随页段变 + 页码），
        // 下方首行 y=70（空档 30 ≥ 1.8×10）→ 系列全剔；正文留
        let mut pages = (0..8)
            .map(|i| {
                let sec = ["logic", "analysis"][(i / 4) as usize];
                page(
                    842.0,
                    vec![
                        line(40.0, sec),
                        line(40.0, &format!("{}", 30 + i)),
                        line(70.0, "First body line of the page stays."),
                        line(400.0, "Body stays"),
                    ],
                )
            })
            .collect::<Vec<_>>();
        let stripped = strip(&mut pages, &[], None);
        assert_eq!(stripped, 16, "{stripped}");
        for p in &pages {
            assert_eq!(texts(p).len(), 2, "{:?}", texts(p));
            assert!(!texts(p).iter().any(|t| t == "logic" || t == "analysis"));
        }
    }

    #[test]
    fn position_series_needs_three_same_parity_pages() {
        // 4 页只有奇页有短脚（2 页）< max(3, ceil(1.2)) → 不剔
        let mut pages = (0..4)
            .map(|i| {
                let mut lines = vec![line(400.0, "Body stays")];
                if i % 2 == 1 {
                    lines.push(line(810.0, &format!("Sec {}", (b'A' + i as u8) as char)));
                }
                page(842.0, lines)
            })
            .collect::<Vec<_>>();
        assert_eq!(strip(&mut pages, &[], None), 0);
    }

    #[test]
    fn chapter_start_page_belongs_to_new_bucket() {
        // 10 页、起点 5、模式只在 5/6/7 三页：起点页归新章桶（<=）时落桶 1
        //（5 页、阈值 3，3 恰达剔除）；若归前桶（<）则打散成 1+2、两桶都不
        // 达阈且全书 3<6——变异 <= → < 即红
        let mut pages = (0..10)
            .map(|i| {
                let lines = if (5..8).contains(&i) {
                    vec![line(40.0, "Split Head"), line(400.0, "Body stays")]
                } else {
                    vec![line(400.0, "Body stays")]
                };
                page(842.0, lines)
            })
            .collect::<Vec<_>>();
        let stripped = strip(&mut pages, &[5], None);
        assert_eq!(stripped, 3, "起点页所在新桶 3/5 页恰达阈值: {stripped}");
        for p in pages.iter() {
            let texts: Vec<String> = p
                .lines
                .iter()
                .map(|l| super::super::restore::line_text(&l.chars).text)
                .collect();
            assert_eq!(texts, ["Body stays".to_string()], "{texts:?}");
        }
    }

    #[test]
    fn chapter_bucket_strips_per_chapter_header() {
        // 6 页两章（起点 3）：各章页眉只在本章出现 3 次 = max(3, ceil(1.8))=2 ✓，
        // 全书各 3 次 < 全书阈值 max(3, ceil(3.6))=4——只有桶判据能剔；
        // 页码 "— x —" 全书 6 次 ≥ 4，全书口径照常剔
        let mut pages = (0..6)
            .map(|i| {
                let head = if i < 3 {
                    "Chapter One Head"
                } else {
                    "Chapter Two Head"
                };
                page(
                    842.0,
                    vec![
                        line(40.0, head),
                        line(400.0, "Body stays"),
                        line(810.0, "— x —"),
                    ],
                )
            })
            .collect::<Vec<_>>();
        let stripped = strip(&mut pages, &[3], None);
        assert_eq!(stripped, 12, "两章页眉 6 条 + 页码 6 条: {stripped}");
        for p in &pages {
            let texts: Vec<String> = p
                .lines
                .iter()
                .map(|l| super::super::restore::line_text(&l.chars).text)
                .collect();
            assert_eq!(texts, ["Body stays".to_string()], "{texts:?}");
        }
    }

    #[test]
    fn mid_page_line_never_touched() {
        let mut pages = (0..5)
            .map(|_| page(842.0, vec![line(400.0, "Repeated body")]))
            .collect::<Vec<_>>();
        assert_eq!(strip(&mut pages, &[], None), 0);
        assert_eq!(pages[0].lines.len(), 1);
    }
}
