//! 文字复原（纯函数）：行内空格重建、断词合并、连字规范化、CJK 空格纪律。
//! 阈值口径 10-contracts.md「pdf 前端」——0.25×字号间隙插空格，全部钉死。

use super::RawChar;

/// 相邻字符间隙超过字号的 0.25 倍视为词间空格。
const GAP_FACTOR: f32 = 0.25;

/// 行文本 + 链接跨度（字节区间，指向页内链接下标）。
/// 空格插入与连字展开都会移动字节偏移，跨度随产出同步维护。
#[derive(Debug, Default, Clone)]
pub(crate) struct LineText {
    pub text: String,
    /// (字节起点, 字节终点, 链接下标)；按起点递增、互不重叠。
    pub spans: Vec<(u32, u32, u32)>,
}

pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F   // CJK 标点
        | 0x3040..=0x30FF // 假名
        | 0x3400..=0x4DBF // 扩展 A
        | 0x4E00..=0x9FFF // 基本区
        | 0xF900..=0xFAFF // 兼容表意
        | 0xFF00..=0xFFEF // 全角形式
    )
}

/// 行内字符 → 文本：间隙规则插空格（两侧任一 CJK 不插、连续空格收敛）、
/// 连字规范化（U+FB00–FB06）；链接跨度同步平移。
pub(crate) fn line_text(chars: &[RawChar]) -> LineText {
    let mut out = LineText::default();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && gap_needs_space(&chars[i - 1], c, out.text.ends_with(' ')) {
            out.text.push(' ');
        }
        let start = out.text.len() as u32;
        push_char(&mut out.text, c.ch);
        if let Some(link) = c.link {
            coalesce_span(
                &mut out.spans,
                start,
                out.text.len() as u32,
                link,
                &out.text,
            );
        }
    }
    out
}

/// 间隙规则：字符间隙 > 0.25×字号 → 空格；两侧任一 CJK 不插、
/// 文本已以空格结尾不插（连续空格收敛）。
fn gap_needs_space(prev: &RawChar, cur: &RawChar, ends_with_space: bool) -> bool {
    let gap = cur.x - (prev.x + prev.w);
    gap > GAP_FACTOR * prev.size && !is_cjk(prev.ch) && !is_cjk(cur.ch) && !ends_with_space
}

/// 产出字符：连字 U+FB00–FB06 拆为ASCII 序列，其余原样。
fn push_char(text: &mut String, ch: char) {
    match ch {
        '\u{FB00}' => text.push_str("ff"),
        '\u{FB01}' => text.push_str("fi"),
        '\u{FB02}' => text.push_str("fl"),
        '\u{FB03}' => text.push_str("ffi"),
        '\u{FB04}' => text.push_str("ffl"),
        '\u{FB05}' | '\u{FB06}' => text.push_str("st"),
        ch => text.push(ch),
    }
}

/// 链接跨度合并：相邻同链接字符合并为一个跨度（逐字符产出，不合并会
/// 碎成 <a>单字</a>）；只隔一个补插空格的同链接也合并（夹缝必须确为空格）。
fn coalesce_span(spans: &mut Vec<(u32, u32, u32)>, start: u32, end: u32, link: u32, text: &str) {
    match spans.last_mut() {
        Some(last)
            if last.2 == link
                && (last.1 == start
                    || (start == last.1 + 1 && text.as_bytes()[last.1 as usize] == b' ')) =>
        {
            last.1 = end;
        }
        _ => spans.push((start, end, link)),
    }
}

/// 段落行拼接：行尾连字符 + 次行首小写 → 去连字符不补空格；
/// 任一侧 CJK → 直接拼；否则补一个空格。链接跨度随拼接平移
///（跨行链接不合并——同一链接的多段跨度按各自区间保留）。
pub(crate) fn join_lines(lines: Vec<LineText>) -> LineText {
    let mut iter = lines.into_iter();
    let Some(mut out) = iter.next() else {
        return LineText::default();
    };
    for line in iter {
        if line.text.is_empty() {
            continue;
        }
        let mut joiner = "";
        let ends_hyphen = out.text.ends_with('-');
        let starts_lower = line.text.starts_with(|c: char| c.is_ascii_lowercase());
        if ends_hyphen && starts_lower {
            // 去连字符：末字节删掉；若恰有跨度终止于此则同步收缩
            let cut = out.text.len() as u32 - 1;
            if let Some(last) = out.spans.last_mut() {
                if last.1 == cut + 1 {
                    last.1 -= 1;
                }
            }
            out.text.pop();
            out.spans.retain(|s| s.1 > s.0);
        } else {
            let last_cjk = out.text.chars().next_back().is_some_and(is_cjk);
            let first_cjk = line.text.chars().next().is_some_and(is_cjk);
            if !last_cjk && !first_cjk && !out.text.ends_with(' ') {
                joiner = " ";
            }
        }
        let base = out.text.len() as u32 + joiner.len() as u32;
        out.text.push_str(joiner);
        out.text.push_str(&line.text);
        out.spans.extend(
            line.spans
                .into_iter()
                .map(|(a, b, l)| (a + base, b + base, l)),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(c: char, x: f32, w: f32) -> RawChar {
        RawChar {
            ch: c,
            x,
            w,
            size: 10.0,
            mono: false,
            bold: false,
            link: None,
        }
    }

    fn linked(c: char, x: f32, w: f32, link: u32) -> RawChar {
        RawChar {
            ch: c,
            x,
            w,
            size: 10.0,
            mono: false,
            bold: false,
            link: Some(link),
        }
    }

    #[test]
    fn all_ligature_arms_expand() {
        let seq = "\u{FB00}\u{FB01}\u{FB02}\u{FB03}\u{FB04}\u{FB05}\u{FB06}x";
        let chars: Vec<RawChar> = seq
            .chars()
            .enumerate()
            .map(|(i, c)| ch(c, i as f32 * 5.0, 5.0))
            .collect();
        assert_eq!(line_text(&chars).text, "fffiflffifflststx");
    }

    #[test]
    fn gap_inserts_single_space_between_latin() {
        let mut chars = vec![];
        for (i, c) in "ab".chars().enumerate() {
            chars.push(ch(c, i as f32 * 5.0, 5.0));
        }
        // b 结束于 10.0，c 从 14.0 起 → 间隙 4pt > 0.25×10
        for (i, c) in "cd".chars().enumerate() {
            chars.push(ch(c, 14.0 + i as f32 * 5.0, 5.0));
        }
        assert_eq!(line_text(&chars).text, "ab cd");
    }

    #[test]
    fn tight_gap_no_space() {
        let chars: Vec<RawChar> = "abcd"
            .chars()
            .enumerate()
            .map(|(i, c)| ch(c, i as f32 * 5.0, 5.0))
            .collect();
        assert_eq!(line_text(&chars).text, "abcd");
    }

    #[test]
    fn cjk_never_inserts_space_even_with_gap() {
        // 全角字形天然留白，不插空格
        let chars = vec![ch('中', 0.0, 10.0), ch('文', 14.0, 10.0)];
        assert_eq!(line_text(&chars).text, "中文");
    }

    #[test]
    fn cjk_latin_boundary_no_space() {
        let chars = vec![ch('文', 0.0, 10.0), ch('a', 14.0, 5.0)];
        assert_eq!(line_text(&chars).text, "文a");
    }

    #[test]
    fn ligatures_normalize() {
        let chars: Vec<RawChar> = "\u{FB01}x"
            .chars()
            .enumerate()
            .map(|(i, c)| ch(c, i as f32 * 5.0, 5.0))
            .collect();
        assert_eq!(line_text(&chars).text, "fix");
    }

    #[test]
    fn link_span_tracks_inserted_space() {
        // 链接字符 a 与后续 b 之间插空格：跨度只盖 a
        let chars = vec![linked('a', 0.0, 5.0, 7), ch('b', 14.0, 5.0)];
        let t = line_text(&chars);
        assert_eq!(t.text, "a b");
        assert_eq!(t.spans, vec![(0, 1, 7)]);
    }

    #[test]
    fn link_span_covers_ligature_expansion() {
        // ﬁ（3 字节）展开为 fi（2 字节），跨度盖住展开后的两字节
        let chars = vec![linked('\u{FB01}', 0.0, 5.0, 2)];
        let t = line_text(&chars);
        assert_eq!(t.text, "fi");
        assert_eq!(t.spans, vec![(0, 2, 2)]);
    }

    #[test]
    fn join_dehyphenates_lowercase() {
        let out = join_lines(vec![lt("docu-"), lt("mentation")]);
        assert_eq!(out.text, "documentation");
    }

    #[test]
    fn join_dehyphenate_shrinks_span_ending_at_hyphen() {
        // "docu-" 整词是链接：去连字符后跨度收缩 1 字节
        let mut a = lt("docu-");
        a.spans = vec![(0, 5, 1)];
        let out = join_lines(vec![a, lt("mentation")]);
        assert_eq!(out.text, "documentation");
        assert_eq!(out.spans, vec![(0, 4, 1)]);
    }

    #[test]
    fn join_keeps_hyphen_before_uppercase() {
        assert_eq!(
            join_lines(vec![lt("inter-"), lt("National")]).text,
            "inter- National"
        );
    }

    #[test]
    fn join_cjk_no_space() {
        assert_eq!(join_lines(vec![lt("第一"), lt("段落")]).text, "第一段落");
    }

    #[test]
    fn join_latin_inserts_space_and_shifts_spans() {
        let mut b = lt("bar");
        b.spans = vec![(0, 3, 4)];
        let out = join_lines(vec![lt("foo"), b]);
        assert_eq!(out.text, "foo bar");
        assert_eq!(out.spans, vec![(4, 7, 4)]);
    }

    #[test]
    fn join_empty_lines_skipped() {
        assert_eq!(join_lines(vec![lt("a"), lt(""), lt("b")]).text, "a b");
    }

    fn lt(s: &str) -> LineText {
        LineText {
            text: s.to_string(),
            spans: vec![],
        }
    }
}
