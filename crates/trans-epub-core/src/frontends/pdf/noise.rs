//! 噪音剔除（纯函数）：页眉/页脚/页码跨页重复模式检测。
//! 口径 10-contracts.md「pdf 前端」：±8% 页高外沿带内、规范化文本跨页
//! 出现 ≥ max(3, 60% 页数) 判噪音；总页数 < 3 不启用。

use std::collections::{BTreeMap, BTreeSet};

use super::{RawLine, RawPage};

/// 顶部带：基线 y < 页高 8%。
const TOP_BAND: f32 = 0.08;
/// 底部带：基线 y > 页高 92%。
const BOTTOM_BAND: f32 = 0.92;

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

/// 原地剔除噪音行，返回剔除行数。跨页证据不足（< 3 页 / 次数不够）不动。
pub(crate) fn strip(pages: &mut [RawPage]) -> usize {
    if pages.len() < 3 {
        return 0;
    }
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    for page in pages.iter() {
        for line in &page.lines {
            if in_band(line, page) {
                let text = super::restore::line_text(&line.chars).text;
                if !text.trim().is_empty() {
                    *counts.entry(normalize(&text)).or_insert(0) += 1;
                }
            }
        }
    }
    // ceil(页数 × 0.6)，下限 3——全整数运算，无浮点
    let threshold = std::cmp::max(3, (pages.len() * 6).div_ceil(10)) as u32;
    let noise: BTreeSet<String> = counts
        .into_iter()
        .filter(|(_, n)| *n >= threshold)
        .map(|(pattern, _)| pattern)
        .collect();
    if noise.is_empty() {
        return 0;
    }
    let mut stripped = 0;
    for page in pages.iter_mut() {
        let (top, bottom) = (TOP_BAND * page.height, BOTTOM_BAND * page.height);
        let before = page.lines.len();
        page.lines.retain(|line| {
            let in_band = line.y < top || line.y > bottom;
            !in_band || !noise.contains(&normalize(&super::restore::line_text(&line.chars).text))
        });
        stripped += before - page.lines.len();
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
        }
    }

    #[test]
    fn normalize_maps_digits_and_collapses_space() {
        assert_eq!(normalize("— 12 —"), "— # —");
        assert_eq!(normalize("  a   b "), "a b");
    }

    #[test]
    fn short_doc_never_strips() {
        // 总页数 < 3：带内行再重复也证据不足，不动
        let mut two = vec![
            page(842.0, vec![line(40.0, "Header")]),
            page(842.0, vec![line(40.0, "Header")]),
        ];
        assert_eq!(strip(&mut two), 0);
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
        let stripped = strip(&mut pages);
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
        // 只出现 2 次的带内行（< max(3, 3)）不剔
        let mut pages = (0..5)
            .map(|i| {
                let lines = if i < 2 {
                    vec![line(40.0, "Rare header"), line(810.0, "— x —")]
                } else {
                    vec![line(40.0, "Common header"), line(810.0, "— x —")]
                };
                page(842.0, lines)
            })
            .collect::<Vec<_>>();
        strip(&mut pages);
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

    #[test]
    fn mid_page_line_never_touched() {
        let mut pages = (0..5)
            .map(|_| page(842.0, vec![line(400.0, "Repeated body")]))
            .collect::<Vec<_>>();
        assert_eq!(strip(&mut pages), 0);
        assert_eq!(pages[0].lines.len(), 1);
    }
}
