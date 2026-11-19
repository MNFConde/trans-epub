//! toc 解析双轨（契约 10-contracts「epub 前端·probe/load」）：EPUB3
//! nav.xhtml 是 XHTML——走 scraper 容错解析（与内容文档同轨）；EPUB2
//! toc.ncx 是结构 XML——走 quick-xml。

use ego_tree::iter::Edge;
use scraper::node::Node;
use trans_epub_contract::error::BuildError;

use crate::dom;

use super::opf;

/// toc 条目（嵌套不拍平）；href 原样保留（可含 `#frag` 与
/// percent-encoding，解析统一走 refs::resolve_rel）。
#[derive(Debug)]
pub(crate) struct TocEntry {
    pub title: String,
    pub href: String,
    pub children: Vec<TocEntry>,
}

/// EPUB3 nav.xhtml：优先取 `epub:type="toc"` 的 nav，缺省回退首个 nav；
/// 无 nav 或其下无 ol → None（调用方回退 ncx）。
pub(crate) fn parse_nav(bytes: &[u8]) -> Option<Vec<TocEntry>> {
    let (text, _lossy) = super::clean::decode_xml(bytes);
    let html = scraper::Html::parse_document(&text);
    let navs = dom::select_ids(&html, &dom::selector("nav"));
    // html5ever 把 epub:type 解析为 prefix=epub/local=type，dom::get_attr
    // 按 local 匹配即可命中
    let chosen = navs
        .iter()
        .copied()
        .find(|id| dom::get_attr(&html, *id, "type").as_deref() == Some("toc"))
        .or_else(|| navs.first().copied())?;
    let ol = first_descendant(&html, chosen, "ol")?;
    Some(collect_li_list(&html, ol))
}

/// EPUB2 toc.ncx：navPoint 嵌套栈；无 navPoint → None。畸形 XML → Err。
pub(crate) fn parse_ncx(bytes: &[u8]) -> Result<Option<Vec<TocEntry>>, BuildError> {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut roots: Vec<TocEntry> = Vec::new();
    let mut stack: Vec<TocEntry> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(e)) => {
                match super::opf::local(e.name().as_ref()).as_str() {
                    "navpoint" => stack.push(TocEntry {
                        title: String::new(),
                        href: String::new(),
                        children: Vec::new(),
                    }),
                    "content" => {
                        if let Some(top) = stack.last_mut() {
                            for a in e.attributes().flatten() {
                                if opf::local(a.key.as_ref()) == "src" {
                                    top.href = opf::attr_value(&a.value);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(quick_xml::events::Event::Empty(e)) => {
                if opf::local(e.name().as_ref()) == "content" {
                    if let Some(top) = stack.last_mut() {
                        for a in e.attributes().flatten() {
                            if opf::local(a.key.as_ref()) == "src" {
                                top.href = opf::attr_value(&a.value);
                            }
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Text(t)) => {
                // navPoint 内的文本（navLabel/text）即标题；navPoint 外
                // 的 docTitle 等不收。decode 解出转义态，实体再反转义
                if let Some(top) = stack.last_mut() {
                    let decoded = t.decode().unwrap_or_default();
                    let unescaped = quick_xml::escape::unescape(&decoded)
                        .unwrap_or_else(|_| decoded.clone())
                        .into_owned();
                    top.title.push_str(&unescaped);
                }
            }
            Ok(quick_xml::events::Event::CData(t)) => {
                if let Some(top) = stack.last_mut() {
                    // CDATA 无实体，decode 即原文
                    top.title.push_str(&t.decode().unwrap_or_default());
                }
            }
            Ok(quick_xml::events::Event::GeneralRef(r)) => {
                // 实体引用（&amp;/&lt;/&#x27;…）：包回 &…; 形态走 unescape
                if let Some(top) = stack.last_mut() {
                    let name = r.decode().unwrap_or_default();
                    if let Ok(s) = quick_xml::escape::unescape(&format!("&{name};")) {
                        top.title.push_str(&s);
                    }
                }
            }
            Ok(quick_xml::events::Event::End(e)) => {
                if opf::local(e.name().as_ref()) == "navpoint" {
                    if let Some(mut done) = stack.pop() {
                        done.title = done.title.trim().to_string();
                        if let Some(parent) = stack.last_mut() {
                            parent.children.push(done);
                        } else {
                            roots.push(done);
                        }
                    }
                }
            }
            Ok(quick_xml::events::Event::Eof) => break,
            Err(e) => {
                return Err(BuildError::Source(format!("epub toc.ncx 解析失败: {e}")));
            }
            _ => {}
        }
    }
    Ok((!roots.is_empty()).then_some(roots))
}

// —— nav.xhtml 树遍历 ——

fn first_descendant(
    html: &scraper::Html,
    root: ego_tree::NodeId,
    tag: &str,
) -> Option<ego_tree::NodeId> {
    let node = html.tree.get(root)?;
    node.traverse()
        .filter_map(|edge| match edge {
            Edge::Open(n) => Some(n.id()),
            Edge::Close(_) => None,
        })
        .find(|id| dom::tag_name(html, *id).as_deref() == Some(tag))
}

/// ol 的 li 子项 → entries：li 的直接 a 子节点给 title/href，孙 ol 递归；
/// 无 a 的 li 视为纯分组（子项上提）。
fn collect_li_list(html: &scraper::Html, ol_id: ego_tree::NodeId) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for li in child_elements(html, ol_id) {
        if dom::tag_name(html, li).as_deref() != Some("li") {
            continue;
        }
        let kids = child_elements(html, li);
        let a = kids
            .iter()
            .copied()
            .find(|id| dom::tag_name(html, *id).as_deref() == Some("a"));
        let sub_ol = kids
            .iter()
            .copied()
            .find(|id| dom::tag_name(html, *id).as_deref() == Some("ol"));
        let children = sub_ol
            .map(|ol| collect_li_list(html, ol))
            .unwrap_or_default();
        match a {
            Some(a) => {
                let title = dom::text_content(html, a).trim().to_string();
                let href = dom::get_attr(html, a, "href").unwrap_or_default();
                out.push(TocEntry {
                    title,
                    href,
                    children,
                });
            }
            None => out.extend(children), // 纯分组 li：无标签无链接，子项上提
        }
    }
    out
}

fn child_elements(html: &scraper::Html, id: ego_tree::NodeId) -> Vec<ego_tree::NodeId> {
    html.tree
        .get(id)
        .map(|n| {
            n.children()
                .filter(|c| matches!(c.value(), Node::Element(_)))
                .map(|c| c.id())
                .collect()
        })
        .unwrap_or_default()
}

// —— nav.xhtml 树遍历 ——

#[cfg(test)]
mod tests {
    use super::*;

    const NAV: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<body>
  <nav epub:type="toc" id="toc">
    <h1>Contents</h1>
    <ol>
      <li><a href="Text/ch1.xhtml">Chapter One</a></li>
      <li><a href="Text/ch2.xhtml#sec">Chapter Two</a>
        <ol>
          <li><a href="Text/ch2a.xhtml">Two A</a></li>
        </ol>
      </li>
      <li><span>分组无链接</span>
        <ol><li><a href="Text/ch3.xhtml">Chapter Three</a></li></ol>
      </li>
    </ol>
  </nav>
  <nav epub:type="landmarks"><ol><li><a href="Text/ch1.xhtml">Start</a></li></ol></nav>
</body>
</html>
"#;

    #[test]
    fn parses_nav_preferring_toc_type() {
        let entries = parse_nav(NAV.as_bytes()).expect("nav parsed");
        assert_eq!(entries.len(), 3, "landmarks nav 不得混入");
        assert_eq!(entries[0].title, "Chapter One");
        assert_eq!(entries[0].href, "Text/ch1.xhtml");
        assert_eq!(entries[1].href, "Text/ch2.xhtml#sec", "fragment 原样保留");
        assert_eq!(entries[1].children.len(), 1);
        assert_eq!(entries[1].children[0].title, "Two A");
        // 纯分组 li 上提子项
        assert_eq!(entries[2].title, "Chapter Three");
    }

    #[test]
    fn nav_without_toc_type_falls_back_to_first() {
        let nav = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
        <nav><ol><li><a href="a.xhtml">A</a></li></ol></nav></body></html>"#;
        let entries = parse_nav(nav.as_bytes()).expect("fallback first nav");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "A");
    }

    #[test]
    fn no_nav_returns_none() {
        assert!(parse_nav(b"<html><body><p>x</p></body></html>").is_none());
    }

    const NCX: &str = r#"<?xml version="1.0"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">
  <head/><docTitle><text>Old Book</text></docTitle>
  <navMap>
    <navPoint id="n1" playOrder="1">
      <navLabel><text>Chapter One</text></navLabel>
      <content src="ch1.htm"/>
    </navPoint>
    <navPoint id="n2" playOrder="2">
      <navLabel><text>Chapter Two</text></navLabel>
      <content src="ch2.htm#sec"/>
      <navPoint id="n2a" playOrder="3">
        <navLabel><text>Two A</text></navLabel>
        <content src="ch2a.htm"/>
      </navPoint>
    </navPoint>
  </navMap>
</ncx>
"#;

    #[test]
    fn parses_ncx_nested() {
        let entries = parse_ncx(NCX.as_bytes())
            .expect("ncx parsed")
            .expect("entries");
        assert_eq!(entries.len(), 2, "docTitle 不入 navMap 条目");
        assert_eq!(entries[0].title, "Chapter One");
        assert_eq!(entries[0].href, "ch1.htm");
        assert_eq!(entries[1].href, "ch2.htm#sec");
        assert_eq!(entries[1].children[0].title, "Two A");
    }

    #[test]
    fn ncx_without_navmap_returns_none() {
        let ncx = r#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><head/></ncx>"#;
        assert!(parse_ncx(ncx.as_bytes()).expect("parsed").is_none());
    }

    #[test]
    fn ncx_malformed_is_error() {
        let err = parse_ncx(b"<ncx></navx>").expect_err("malformed");
        assert!(err.to_string().contains("toc.ncx"), "{err}");
    }
}
