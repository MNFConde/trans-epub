//! 内容文档清洗（契约 10-contracts「epub 前端·清洗」）：body 抽取 +
//! 全丢口径属性剥除 + XML 安全序列化（dom.rs 单点）。
//!
//! 清洗清单：只取 `<body>` 子节点进章 HTML（head 整体不进）；逐元素剥
//! `style` 属性、`on*` 事件属性、`epub:type`；script/style/noscript/
//! template 由 dom.rs 序列化单点丢弃；link/meta/base/iframe/object/
//! embed 整体移除（序列化不管的非正文引用面）。src/href 原样保留
//! （引用改写只属于 link-rewrite pass）。

use ego_tree::iter::Edge;
use scraper::node::Node;

use crate::dom;

/// 序列化不管、但属非正文引用面的元素（scripted/嵌入对象非目标）。
const DROPPED_BODY_ELEMENTS: &[&str] = &["link", "meta", "base", "iframe", "object", "embed"];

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
    let mut html = scraper::Html::parse_document(&text);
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

    // 清洗（可变 pass）：属性剥除 + 非正文元素移除
    for id in descendant_ids(&html, body_id) {
        strip_presentational_attrs(&mut html, id);
    }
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

/// 全丢口径属性剥除：`style`、`on*`（无前缀）、`epub:type`（有 epub
/// 前缀的 type——不能按 local 剥，避免误杀 `<ol type="a">` 类合法属性）。
fn strip_presentational_attrs(html: &mut scraper::Html, id: ego_tree::NodeId) {
    if let Some(mut node) = html.tree.get_mut(id) {
        if let Node::Element(el) = node.value() {
            let mut drop_idx: Vec<usize> = Vec::new();
            for (i, (k, _)) in el.attrs.iter().enumerate() {
                let prefix: Option<&str> = k.prefix.as_deref();
                let local: &str = k.local.as_ref();
                if local == "style"
                    || (prefix == Some("epub") && local == "type")
                    || local == "epub:type"
                    || (prefix.is_none() && local.starts_with("on"))
                {
                    drop_idx.push(i);
                }
            }
            for i in drop_idx.into_iter().rev() {
                el.attrs.shift_remove_index(i);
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
}
