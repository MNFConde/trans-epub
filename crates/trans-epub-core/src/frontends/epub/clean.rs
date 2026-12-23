//! 内容文档清洗（契约 10-contracts「epub 前端·清洗」）：body 抽取 +
//! 全丢口径属性白名单（2026-12-23 实书取证补）+ 呈现元素展开 + 章内
//! id 去重 + XML 安全序列化（dom.rs 单点）。
//!
//! 清洗清单：只取 `<body>` 子节点进章 HTML（head 整体不进）；逐元素只留
//! 语义/结构/合法排版属性（白名单，其余外来/排版属性全剥——style/on*/
//! epub:type/Calibre 自定义属性/align/百分比 width 等）；呈现元素
//! center/font/big/tt/strike 去标签留子节点；章内重复 id 保首次、后续
//! 剥除；script/style/noscript/template 由 dom.rs 序列化单点丢弃；
//! link/meta/base/iframe/object/embed 整体移除（序列化不管的非正文
//! 引用面）。src/href 原样保留（引用改写只属于 link-rewrite pass）。

use std::collections::HashSet;

use ego_tree::iter::Edge;
use scraper::node::Node;

use crate::dom;

/// 序列化不管、但属非正文引用面的元素（scripted/嵌入对象非目标）。
const DROPPED_BODY_ELEMENTS: &[&str] = &["link", "meta", "base", "iframe", "object", "embed"];

/// 呈现元素（HTML5 内容模型不允许）：去标签留子节点。
const UNWRAPPED_BODY_ELEMENTS: &[&str] = &["center", "font", "big", "tt", "strike"];

/// HTML5 void 元素：自闭合斜杠是合法形态，不参与自闭合归一。
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// raw text 元素：元素内容不是标签（不参与自闭合归一）。
const RAW_TEXT_ELEMENTS: &[&str] = &[
    "script",
    "style",
    "textarea",
    "title",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
];

/// HTML 命名空间（html5ever 解析产出的普通 HTML 元素命名空间）。
const HTML_NS: &str = "http://www.w3.org/1999/xhtml";

/// HTML5 标准元素（HTML 命名空间）。不在表内且非 svg/mathml 命名空间的
/// 元素 → 去标签留子节点（源侧脏标签直传会触发 epubcheck RSC-005）。
const HTML5_ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// 属性白名单（任意元素都留的语义/结构面）：prefix 不敏感（xlink:href、
/// xml:lang 的 local 即 href/lang）。
const KEPT_ATTRS: &[&str] = &[
    "id", "class", "href", "src", "alt", "title", "lang", "dir", "role", "colspan", "rowspan",
    "headers", "scope", "start", "reversed", "value", "open", "datetime", "cite",
];

/// 清洗后的章内容。
#[derive(Debug)]
pub(crate) struct CleanedChapter {
    /// body 子节点序列化产物（干净 HTML，src/href 原样）。
    pub html: String,
    /// 正文首个非空 h1（章题链第二级）。
    pub h1: Option<String>,
    /// img src / svg image href 原样值（资产登记引用驱动）。
    pub refs: Vec<String>,
    /// 解码有损（编码不是合法 UTF-8/UTF-16）——调用方记 EncodingLossy。
    pub lossy: bool,
}

/// 解码：BOM 嗅探内建（encoding_rs decode 会按 BOM 切换编码，EPUB 内容
/// 文档合法编码为 UTF-8/UTF-16）；非法字节替换 U+FFFD 并置 lossy。
pub(crate) fn decode_xml(bytes: &[u8]) -> (String, bool) {
    let (text, _enc, had_errors) = encoding_rs::UTF_8.decode(bytes);
    (text.into_owned(), had_errors)
}

/// 清洗一个内容文档。html5ever 容错解析恒补 `<body>`（无 body 的输入
/// 产出空章），故无 Err 面。
pub(crate) fn clean_chapter(bytes: &[u8]) -> CleanedChapter {
    let (text, lossy) = decode_xml(bytes);
    let normalized = normalize_xhtml_self_closing(&text);
    let mut html = scraper::Html::parse_document(&normalized);
    let body_id = dom::select_ids(&html, &dom::selector("body"))
        .first()
        .copied();

    let Some(body_id) = body_id else {
        // 理论不可达（parse_document 恒产 body）；防御性返回空章
        return CleanedChapter {
            html: String::new(),
            h1: None,
            refs: Vec::new(),
            lossy,
        };
    };

    // 收集（不变 pass）：引用 + 首个非空 h1
    let mut refs = Vec::new();
    for id in descendant_ids(&html, body_id) {
        match dom::tag_name(&html, id).as_deref() {
            Some("img") => {
                if let Some(src) = dom::get_attr(&html, id, "src") {
                    refs.push(src);
                }
            }
            // svg 包裹图像：svg2 用 href，遗留用 xlink:href（local 同名）
            Some("image") => {
                if let Some(href) = dom::get_attr(&html, id, "href") {
                    refs.push(href);
                }
            }
            _ => {}
        }
    }
    let h1 = dom::select_ids(&html, &dom::selector("h1"))
        .into_iter()
        .map(|id| dom::text_content(&html, id).trim().to_string())
        .find(|t| !t.is_empty());

    // 清洗（可变 pass）：呈现元素展开 → 属性白名单剥除 → 章内 id 去重
    // → 非正文元素移除
    for tag in UNWRAPPED_BODY_ELEMENTS {
        for id in dom::select_ids(&html, &dom::selector(tag)) {
            dom::unwrap_element(&mut html, id);
        }
    }
    unwrap_unknown_elements(&mut html, body_id);
    for id in descendant_ids(&html, body_id) {
        strip_presentational_attrs(&mut html, id);
    }
    dedupe_ids(&mut html, body_id);
    for tag in DROPPED_BODY_ELEMENTS {
        for id in dom::select_ids(&html, &dom::selector(tag)) {
            dom::remove_element(&mut html, id);
        }
    }
    let html_out = dom::serialize_children(&html, body_id);
    CleanedChapter {
        html: html_out,
        h1,
        refs,
        lossy,
    }
}

/// XHTML 自闭合归一（2026-12-24 二轮取证）：html5ever 是 HTML5 解析器，
/// 对非 void HTML 元素忽略自闭合斜杠——O'Reilly EPUB2 的 `<a id="x"/>`
/// 索引锚会被当成开标签，把后续正文吞进 `<a>` 直至下一个 `<a>`（实书
/// 178 条 RSC-005）。解析前把 `<tag .../>`（非 void、非 raw text）改写为
/// `<tag ...></tag>`；注释/CDATA/raw text 元素内容不参与。
fn normalize_xhtml_self_closing(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let next = text[i..].find('<').map(|p| i + p).unwrap_or(bytes.len());
            out.push_str(&text[i..next]);
            i = next;
            continue;
        }
        if text[i..].starts_with("<!--") {
            let end = text[i + 4..]
                .find("-->")
                .map(|p| i + 4 + p + 3)
                .unwrap_or(bytes.len());
            out.push_str(&text[i..end]);
            i = end;
            continue;
        }
        if text[i..].starts_with("<![CDATA[") {
            let end = text[i + 9..]
                .find("]]>")
                .map(|p| i + 9 + p + 3)
                .unwrap_or(bytes.len());
            out.push_str(&text[i..end]);
            i = end;
            continue;
        }
        // 找标签结束 '>'（跳过引号内的 '>'）
        let mut j = i + 1;
        let mut quote: Option<u8> = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            j += 1;
        }
        if j >= bytes.len() {
            out.push_str(&text[i..]);
            break;
        }
        let token = &text[i..=j];
        // 非开始标签（闭合标签 / PI / 声明 / 注释）原样复制
        if !(token.len() > 2 && token.as_bytes()[1].is_ascii_alphabetic()) {
            out.push_str(token);
            i = j + 1;
            continue;
        }
        let mut name_end = 1;
        while name_end < token.len() {
            let b = token.as_bytes()[name_end];
            if b.is_ascii_alphanumeric() || b == b'-' || b == b':' {
                name_end += 1;
            } else {
                break;
            }
        }
        let name = &token[1..name_end];
        let lower = name.to_ascii_lowercase();
        let inner = &token[name_end..token.len() - 1];
        let trimmed = inner.trim_end();
        let self_closing = trimmed.ends_with('/');
        if self_closing && !VOID_ELEMENTS.contains(&lower.as_str()) {
            let attrs = trimmed[..trimmed.len() - 1].trim_end();
            out.push('<');
            out.push_str(name);
            out.push_str(attrs);
            out.push('>');
            out.push_str("</");
            out.push_str(&lower);
            out.push('>');
        } else {
            out.push_str(token);
        }
        i = j + 1;
        // raw text 元素内容整段复制，避免把脚本/样式里的 `<` 当标签扫
        if !self_closing && RAW_TEXT_ELEMENTS.contains(&lower.as_str()) {
            let needle = format!("</{lower}");
            let hay = text[i..].to_ascii_lowercase();
            if let Some(pos) = hay.find(&needle) {
                let close_start = i + pos;
                let close_end = text[close_start..]
                    .find('>')
                    .map(|p| close_start + p + 1)
                    .unwrap_or(bytes.len());
                out.push_str(&text[i..close_end]);
                i = close_end;
            } else {
                out.push_str(&text[i..]);
                break;
            }
        }
    }
    out
}

/// 未知元素去标签留子节点：HTML 命名空间下不在 [`HTML5_ELEMENTS`] 的
/// 元素（源侧脏标签 `<step_id>` 等）展开；svg/mathml 外来命名空间子树
/// 原样保留（它们本就不在 HTML5 元素表内）。逆文档序展开，子节点先于
/// 父节点，节点 id 不失效。
fn unwrap_unknown_elements(html: &mut scraper::Html, root: ego_tree::NodeId) {
    let unknown: Vec<ego_tree::NodeId> = descendant_ids(html, root)
        .into_iter()
        .filter(|&id| {
            let Some(node) = html.tree.get(id) else {
                return false;
            };
            let Node::Element(el) = node.value() else {
                return false;
            };
            let ns: &str = el.name.ns.as_ref();
            let local: &str = el.name.local.as_ref();
            ns == HTML_NS && !HTML5_ELEMENTS.contains(&local)
        })
        .collect();
    for id in unknown.into_iter().rev() {
        dom::unwrap_element(html, id);
    }
}

/// 全丢口径属性白名单判定：语义/结构/合法排版属性才留；`style`、`on*`、
/// `epub:type`、Calibre 自定义属性、`align`/`valign`、百分比尺寸等外来与
/// 排版属性一律剥除（2026-12-23 实书取证补——直传会触发 epubcheck RSC-005）。
fn attr_allowed(tag: &str, prefix: Option<&str>, local: &str, value: &str) -> bool {
    // epub:type（前缀或未规范化的复合名）与源 xmlns 声明不进白名单
    if prefix == Some("epub") || local == "epub:type" || local == "xmlns" {
        return false;
    }
    if local.starts_with("aria-") {
        return true;
    }
    if KEPT_ATTRS.contains(&local) {
        return true;
    }
    if (tag == "svg" || tag == "image")
        && (local.eq_ignore_ascii_case("viewBox")
            || local.eq_ignore_ascii_case("preserveAspectRatio"))
    {
        return true;
    }
    match local {
        // 合法 type：<ol type="a"> / <li type="1">（epub:type 已在上方挡掉）
        "type" => matches!(tag, "ol" | "li"),
        // 尺寸：仅图像类元素且值必须纯整数（百分比 width 是 RSC-005 主源）
        "width" | "height" => {
            matches!(tag, "img" | "svg" | "image")
                && !value.is_empty()
                && value.bytes().all(|b| b.is_ascii_digit())
        }
        "version" => tag == "svg",
        "space" => prefix == Some("xml"),
        _ => false,
    }
}

fn strip_presentational_attrs(html: &mut scraper::Html, id: ego_tree::NodeId) {
    if let Some(mut node) = html.tree.get_mut(id) {
        if let Node::Element(el) = node.value() {
            let tag = el.name.local.to_string();
            let mut drop_idx: Vec<usize> = Vec::new();
            for (i, (k, v)) in el.attrs.iter().enumerate() {
                if !attr_allowed(&tag, k.prefix.as_deref(), k.local.as_ref(), v) {
                    drop_idx.push(i);
                }
            }
            for i in drop_idx.into_iter().rev() {
                el.attrs.shift_remove_index(i);
            }
        }
    }
}

/// 章内 id 唯一：保留首次出现，后续重复（含空值）剥除 `id` 属性——源侧
/// 脏数据直传会触发 epubcheck RSC-005 Duplicate ID。
fn dedupe_ids(html: &mut scraper::Html, root: ego_tree::NodeId) {
    let mut seen: HashSet<String> = HashSet::new();
    for id in descendant_ids(html, root) {
        if id == root {
            continue;
        }
        if let Some(val) = dom::get_attr(html, id, "id") {
            if val.is_empty() || !seen.insert(val) {
                dom::remove_attr(html, id, "id");
            }
        }
    }
}

fn descendant_ids(html: &scraper::Html, root: ego_tree::NodeId) -> Vec<ego_tree::NodeId> {
    let Some(node) = html.tree.get(root) else {
        return Vec::new();
    };
    node.traverse()
        .filter_map(|edge| match edge {
            Edge::Open(n) => Some(n.id()),
            Edge::Close(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRTY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head>
  <title>Doc</title>
  <link rel="stylesheet" type="text/css" href="Styles/main.css"/>
  <style>body { color: red }</style>
</head>
<body>
  <h1 style="margin-top: 2em" epub:type="chapter">Hello</h1>
  <p class="lead" onclick="evil()">Text with <span epub:type="z3998:fiction">span</span>.</p>
  <style>.lead { font-weight: bold }</style>
  <script>alert(1)</script>
  <p><img src="Images/a.png" alt="a" width="300"/></p>
  <figure><img src="../Images/b.jpg" alt="b"/></figure>
  <svg width="10" height="10"><image href="Images/c.svg"/></svg>
  <iframe src="https://evil.example"></iframe>
  <h2 id="sec">Section</h2>
</body>
</html>
"#;

    #[test]
    fn strips_presentational_and_keeps_semantic() {
        let c = clean_chapter(DIRTY.as_bytes());
        assert!(!c.lossy);
        // head 不进：无 link/style 遗留
        assert!(!c.html.contains("main.css"));
        assert!(!c.html.contains("color: red"));
        // style 属性剥除
        assert!(!c.html.contains("margin-top"));
        // epub:type 剥除（含 z3998 前缀复合值）
        assert!(!c.html.contains("epub:type"));
        // 事件属性剥除
        assert!(!c.html.contains("onclick"));
        // body 内 style/script 丢弃（dom.rs 序列化单点）
        assert!(!c.html.contains("font-weight"));
        assert!(!c.html.contains("alert"));
        // iframe 整体移除
        assert!(!c.html.contains("evil.example"));
        // 语义层存活：class/id/h1/h2
        assert!(c.html.contains(r#"class="lead""#));
        assert!(c.html.contains(r#"id="sec""#));
        assert!(c.html.contains("<h1>Hello</h1>"));
        assert!(c.html.contains("<h2"));
        // 引用原样（改写归 link-rewrite）
        assert!(c.html.contains(r#"src="Images/a.png""#));
    }

    #[test]
    fn collects_image_refs_including_svg_wrapped() {
        let c = clean_chapter(DIRTY.as_bytes());
        assert_eq!(
            c.refs,
            vec![
                "Images/a.png".to_string(),
                "../Images/b.jpg".to_string(),
                "Images/c.svg".to_string(),
            ]
        );
        assert_eq!(c.h1.as_deref(), Some("Hello"));
    }

    #[test]
    fn html_without_body_yields_empty_chapter() {
        // html5ever 容错解析恒补 <body>：无正文输入产出空章（不报错）
        let c = clean_chapter(b"<html><head><title>t</title></head></html>");
        assert_eq!(c.html, "");
        assert!(c.refs.is_empty() && c.h1.is_none());
    }

    #[test]
    fn lossy_decode_is_flagged() {
        // 非法 UTF-8 字节 → U+FFFD + lossy 标记
        let bytes = b"<html><body><p>ab\xff\xfecd</p></body></html>".to_vec();
        let c = clean_chapter(&bytes);
        assert!(c.lossy);
        assert!(c.html.contains("\u{FFFD}"));
    }

    #[test]
    fn utf16_bom_decodes() {
        // UTF-16LE BOM + 内容（encoding_rs 按 BOM 切换）
        let content =
            "<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><p>中文</p></body></html>";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in content.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let c = clean_chapter(&bytes);
        assert!(!c.lossy);
        assert!(c.html.contains("中文"));
    }

    #[test]
    fn ol_type_attr_survives() {
        // epub:type 剥除不能误杀 <ol type="a">（local 同名不同前缀）
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <ol type="a"><li>x</li></ol></body></html>"#;
        let c = clean_chapter(doc);
        assert!(c.html.contains(r#"type="a""#), "合法 type 属性保留");
    }

    #[test]
    fn foreign_and_presentational_attrs_are_dropped() {
        // 2026-12-23 实书取证：白名单外属性直传是 RSC-005 主源
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <p zy-footnote="1" align="center" valign="top">x</p>
        <p><img src="a.png" alt="a" width="50%" height="12"/></p>
        <table align="center" border="1"><tr><td width="50%">c</td></tr></table>
        <svg width="8" height="8" viewBox="0 0 8 8"><image href="c.svg" width="8" height="8"/></svg>
        </body></html>"#;
        let c = clean_chapter(doc);
        assert!(!c.html.contains("zy-footnote"), "{}", c.html);
        assert!(!c.html.contains("align="), "{}", c.html);
        assert!(!c.html.contains("valign="), "{}", c.html);
        assert!(!c.html.contains("border="), "{}", c.html);
        assert!(!c.html.contains("50%"), "百分比尺寸必须剥除：{}", c.html);
        // 合法排版属性存活：整数尺寸 + svg viewBox
        assert!(c.html.contains(r#"height="12""#), "{}", c.html);
        assert!(c.html.contains(r#"width="8""#), "{}", c.html);
        assert!(c.html.contains("viewBox"), "{}", c.html);
    }

    #[test]
    fn presentational_elements_are_unwrapped() {
        // center/font 不合法于 HTML5 内容模型：去标签留子节点
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <center><p><font color="red">keep me</font></p></center></body></html>"#;
        let c = clean_chapter(doc);
        assert!(!c.html.contains("<center"), "{}", c.html);
        assert!(!c.html.contains("<font"), "{}", c.html);
        assert!(c.html.contains("keep me"), "{}", c.html);
        assert!(c.html.contains("<p>"), "{}", c.html);
    }

    #[test]
    fn xhtml_self_closing_non_void_is_expanded() {
        // O'Reilly EPUB2 索引锚 `<a id="x"/>`：不归一会吞掉后续正文
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <p>Type hints.<a data-type="indexterm" id="idx"/> For models.<em/></p>
        <dl><dt><a id="co1"/></dt><dd>x</dd></dl>
        <script>var s = "<a/>";</script>
        </body></html>"#;
        let c = clean_chapter(doc);
        assert!(
            c.html
                .contains(r#"<p>Type hints.<a id="idx"></a> For models.<em></em></p>"#),
            "{}",
            c.html
        );
        assert!(
            c.html.contains(r#"<dt><a id="co1"></a></dt><dd>x</dd>"#),
            "{}",
            c.html
        );
    }

    #[test]
    fn unknown_elements_are_unwrapped_but_foreign_kept() {
        // 源侧脏标签 `<step_id>` 不是 HTML5 元素：去标签留子节点（epubcheck
        // RSC-005 主源）；svg 命名空间子树保留
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <p><code>{{steps.<step_id>.*}}</step_id></code></p>
        <o:p>word</o:p>
        <svg xmlns="http://www.w3.org/2000/svg"><rect width="8" height="8"/></svg>
        </body></html>"#;
        let c = clean_chapter(doc);
        assert!(!c.html.contains("step_id"), "{}", c.html);
        assert!(!c.html.contains("o:p"), "{}", c.html);
        assert!(c.html.contains(".*}}"), "{}", c.html);
        assert!(c.html.contains("word"), "{}", c.html);
        assert!(c.html.contains("<rect"), "{}", c.html);
    }

    #[test]
    fn duplicate_ids_keep_first_only() {
        // 源侧脏数据（同章同名 id 两处）→ 保首次，后续剥除
        let doc = br#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <div id="pre2_2"></div><div class="hdr"><span id="pre2_2">t</span></div>
        <p id="ok">p</p></body></html>"#;
        let c = clean_chapter(doc);
        assert_eq!(c.html.matches(r#"id="pre2_2""#).count(), 1, "{}", c.html);
        assert!(c.html.contains(r#"<span>t</span>"#), "{}", c.html);
        assert!(c.html.contains(r#"id="ok""#), "{}", c.html);
    }
}
