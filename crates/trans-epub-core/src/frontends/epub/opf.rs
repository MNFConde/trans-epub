//! OPF package 解析（quick-xml；契约 10-contracts「epub 前端·解析分工」：
//! 结构 XML 不走 html5ever——XML 自闭合条目会被 HTML 解析器吞掉斜杠）。
//!
//! 解析容忍 OPF2/OPF3 差异（dc:* 元数据、manifest/spine 结构同形）；
//! 元素名与属性名按 local name 匹配（带不带 `dc:`/`opf:` 前缀都认），
//! 属性值做 XML 实体反转义。metadata/manifest/spine 不嵌套，用单一
//! section 状态机定域。

use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::Event;
use trans_epub_contract::error::BuildError;

/// manifest 条目。
#[derive(Debug)]
pub(crate) struct ManifestItem {
    pub id: String,
    /// 原样 href（percent-encoding 未解；路径解析统一走 refs::resolve_rel）。
    pub href: String,
    pub media_type: String,
    /// 空格分隔 properties（EPUB3：nav / cover-image …）。
    pub properties: Vec<String>,
}

/// spine 条目。
#[derive(Debug)]
pub(crate) struct SpineItem {
    pub idref: String,
    /// EPUB 语义：非正文流。契约口径 linear="no" → 跳过 + 汇总 warning。
    pub linear: bool,
}

/// OPF package 解析产物。
#[derive(Default, Debug)]
pub(crate) struct OpfPackage {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    /// `<meta name="cover" content="…">`（EPUB2 惯例）。
    pub cover_id: Option<String>,
    pub items: Vec<ManifestItem>,
    pub spine: Vec<SpineItem>,
    /// `<spine toc="…">`（EPUB2 指向 ncx 条目 id）。
    pub toc_id: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Section {
    None,
    Metadata,
    Manifest,
    Spine,
}

/// 解析 OPF package 文档；XML 畸形 → Err（致命轨，调用方定夺）。
pub(crate) fn parse(bytes: &[u8]) -> Result<OpfPackage, BuildError> {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let mut reader = Reader::from_str(&text);
    let mut pkg = OpfPackage::default();
    let mut section = Section::None;
    let mut capture: Option<MetaSlot> = None;
    let mut buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local(e.name().as_ref());
                if section == Section::None {
                    match name.as_str() {
                        "metadata" => section = Section::Metadata,
                        "manifest" => section = Section::Manifest,
                        "spine" => {
                            for a in e.attributes().flatten() {
                                if local(a.key.as_ref()) == "toc" {
                                    pkg.toc_id = Some(attr_value(&a.value));
                                }
                            }
                            section = Section::Spine;
                        }
                        _ => {}
                    }
                }
                match section {
                    Section::Metadata => match name.as_str() {
                        "title" | "creator" | "language" | "description" => {
                            capture = meta_slot(name.as_str());
                            buf.clear();
                        }
                        "meta" => {
                            if let Some(cover) = meta_cover_content(&e) {
                                pkg.cover_id = Some(cover);
                            }
                        }
                        _ => {}
                    },
                    Section::Manifest if name == "item" => {
                        let mut item = ManifestItem {
                            id: String::new(),
                            href: String::new(),
                            media_type: String::new(),
                            properties: Vec::new(),
                        };
                        for a in e.attributes().flatten() {
                            match local(a.key.as_ref()).as_str() {
                                "id" => item.id = attr_value(&a.value),
                                "href" => item.href = attr_value(&a.value),
                                "media-type" => item.media_type = attr_value(&a.value),
                                "properties" => {
                                    item.properties = attr_value(&a.value)
                                        .split_whitespace()
                                        .map(str::to_string)
                                        .collect();
                                }
                                _ => {}
                            }
                        }
                        pkg.items.push(item);
                    }
                    Section::Spine if name == "itemref" => {
                        let mut itemref = SpineItem {
                            idref: String::new(),
                            linear: true,
                        };
                        for a in e.attributes().flatten() {
                            match local(a.key.as_ref()).as_str() {
                                "idref" => itemref.idref = attr_value(&a.value),
                                "linear" => {
                                    itemref.linear =
                                        !attr_value(&a.value).eq_ignore_ascii_case("no")
                                }
                                _ => {}
                            }
                        }
                        pkg.spine.push(itemref);
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                // 自闭合形态（<item/>、<itemref/>、<meta/>、<dc:title/>）
                let name = local(e.name().as_ref());
                match (section, name.as_str()) {
                    (Section::Metadata, "title" | "creator" | "language" | "description") => {
                        capture = meta_slot(name.as_str());
                        buf.clear();
                        finalize_meta(&mut pkg, &mut capture, &mut buf);
                    }
                    (Section::Metadata, "meta") => {
                        if let Some(cover) = meta_cover_content(&e) {
                            pkg.cover_id = Some(cover);
                        }
                    }
                    (Section::Manifest, "item") => parse_item_attrs(&e, &mut pkg),
                    (Section::Spine, "itemref") => parse_itemref_attrs(&e, &mut pkg),
                    _ => {}
                }
            }
            Ok(Event::Text(t)) => {
                if capture.is_some() {
                    // 0.38 把 `&…;` 拆成 GeneralRef 事件，Text 是裸文本；
                    // unescape 兜底防残余转义
                    let decoded = t.decode().unwrap_or_default();
                    buf.push_str(&unescape(&decoded).unwrap_or_else(|_| decoded.clone()));
                }
            }
            Ok(Event::GeneralRef(r)) => {
                // 实体引用（&amp;/&lt;/&#x27;…）：包回 &…; 形态走 unescape
                if capture.is_some() {
                    let name = r.decode().unwrap_or_default();
                    if let Ok(s) = unescape(&format!("&{name};")) {
                        buf.push_str(&s);
                    }
                }
            }
            Ok(Event::CData(t)) => {
                if capture.is_some() {
                    // CDATA 无实体，decode 即原文
                    buf.push_str(&t.decode().unwrap_or_default());
                }
            }
            Ok(Event::End(e)) => {
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "title" | "creator" | "language" | "description" if capture.is_some() => {
                        finalize_meta(&mut pkg, &mut capture, &mut buf)
                    }
                    "metadata" | "manifest" | "spine" => section = Section::None,
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(BuildError::Source(format!("epub OPF 解析失败: {e}"))),
            _ => {}
        }
    }
    Ok(pkg)
}

/// 由 container.xml 取 rootfile full-path（首个 rootfile；EPUB 多 rendition
/// 非目标）。返回 None = 没有可用的 rootfile 条目。
pub(crate) fn rootfile_path(container_xml: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(container_xml).into_owned();
    let mut reader = Reader::from_str(&text);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local(e.name().as_ref()) == "rootfile" {
                    for a in e.attributes().flatten() {
                        if local(a.key.as_ref()) == "full-path" {
                            return Some(attr_value(&a.value));
                        }
                    }
                }
            }
            Ok(Event::Eof) => return None,
            Err(_) => return None,
            _ => {}
        }
    }
}

/// encryption.xml 解析：返回被加密的资源路径集合与是否全部为字体混淆
/// 算法。契约口径（10-contracts「epub 前端·失败双轨」）：spine 内容文档
/// 命中非字体算法加密 → 致命轨；字体混淆条目 → 资产不登记继续。
#[derive(Default, Debug)]
pub(crate) struct EncryptionInfo {
    /// 被加密资源（CipherReference URI，percent-encoding 未解）。
    pub resources: Vec<String>,
    /// 其中走字体混淆算法（IDPF/Adobe）的资源子集下标。
    pub font_algo_idx: Vec<usize>,
}

impl EncryptionInfo {
    /// 资源是否被非字体算法加密（真 DRM）。
    pub(crate) fn is_drm(&self, uri: &str) -> bool {
        self.resources
            .iter()
            .enumerate()
            .any(|(i, r)| r == uri && !self.font_algo_idx.contains(&i))
    }
}

pub(crate) fn parse_encryption(bytes: &[u8]) -> Result<EncryptionInfo, BuildError> {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let mut reader = Reader::from_str(&text);
    let mut info = EncryptionInfo {
        resources: Vec::new(),
        font_algo_idx: Vec::new(),
    };
    // 当前 EncryptedData 的算法；当前 CipherReference 的 URI
    let mut algorithm = String::new();
    let mut cur_uri = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "encryptionmethod" => {
                        for a in e.attributes().flatten() {
                            if local(a.key.as_ref()) == "algorithm" {
                                algorithm = attr_value(&a.value);
                            }
                        }
                    }
                    "cipherreference" => {
                        for a in e.attributes().flatten() {
                            if local(a.key.as_ref()) == "uri" {
                                cur_uri = attr_value(&a.value);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                // 自闭合形态当场收口
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "cipherreference" => {
                        let mut uri = String::new();
                        for a in e.attributes().flatten() {
                            if local(a.key.as_ref()) == "uri" {
                                uri = attr_value(&a.value);
                            }
                        }
                        push_encrypted(&mut info, &algorithm, uri);
                    }
                    "encryptionmethod" => {
                        for a in e.attributes().flatten() {
                            if local(a.key.as_ref()) == "algorithm" {
                                algorithm = attr_value(&a.value);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let name = local(e.name().as_ref());
                match name.as_str() {
                    "cipherreference" => {
                        push_encrypted(&mut info, &algorithm, std::mem::take(&mut cur_uri));
                    }
                    "encrypteddata" => algorithm.clear(),
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(BuildError::Source(format!(
                    "epub encryption.xml 解析失败（加密状态不明）: {e}"
                )));
            }
            _ => {}
        }
    }
    Ok(info)
}

/// 收口一条加密资源；字体混淆算法（IDPF/Adobe）单独记下标。
fn push_encrypted(info: &mut EncryptionInfo, algorithm: &str, uri: String) {
    if uri.is_empty() {
        return;
    }
    const FONT_ALGOS: [&str; 2] = [
        "http://www.idpf.org/2008/embedding",
        "http://ns.adobe.com/pdf/enc#RC",
    ];
    if FONT_ALGOS.iter().any(|a| algorithm.eq_ignore_ascii_case(a)) {
        info.font_algo_idx.push(info.resources.len());
    }
    info.resources.push(uri);
}

// —— 小工具 ——

#[derive(Clone, Copy, PartialEq)]
enum MetaSlot {
    Title,
    Creator,
    Language,
    Description,
}

fn meta_slot(name: &str) -> Option<MetaSlot> {
    match name {
        "title" => Some(MetaSlot::Title),
        "creator" => Some(MetaSlot::Creator),
        "language" => Some(MetaSlot::Language),
        "description" => Some(MetaSlot::Description),
        _ => None,
    }
}

fn finalize_meta(pkg: &mut OpfPackage, capture: &mut Option<MetaSlot>, buf: &mut String) {
    let text = buf.trim().to_string();
    match *capture {
        Some(MetaSlot::Title) => pkg.title = Some(text),
        Some(MetaSlot::Creator) if !text.is_empty() => pkg.authors.push(text),
        Some(MetaSlot::Language) => pkg.language = Some(text),
        Some(MetaSlot::Description) => pkg.description = Some(text),
        _ => {}
    }
    *capture = None;
    buf.clear();
}

fn meta_cover_content(e: &quick_xml::events::BytesStart<'_>) -> Option<String> {
    let mut name_cover = false;
    let mut content = None;
    for a in e.attributes().flatten() {
        match local(a.key.as_ref()).as_str() {
            "name" => name_cover = attr_value(&a.value).eq_ignore_ascii_case("cover"),
            "content" => content = Some(attr_value(&a.value)),
            _ => {}
        }
    }
    if name_cover { content } else { None }
}

fn parse_item_attrs(e: &quick_xml::events::BytesStart<'_>, pkg: &mut OpfPackage) {
    let mut item = ManifestItem {
        id: String::new(),
        href: String::new(),
        media_type: String::new(),
        properties: Vec::new(),
    };
    for a in e.attributes().flatten() {
        match local(a.key.as_ref()).as_str() {
            "id" => item.id = attr_value(&a.value),
            "href" => item.href = attr_value(&a.value),
            "media-type" => item.media_type = attr_value(&a.value),
            "properties" => {
                item.properties = attr_value(&a.value)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
            }
            _ => {}
        }
    }
    pkg.items.push(item);
}

fn parse_itemref_attrs(e: &quick_xml::events::BytesStart<'_>, pkg: &mut OpfPackage) {
    let mut itemref = SpineItem {
        idref: String::new(),
        linear: true,
    };
    for a in e.attributes().flatten() {
        match local(a.key.as_ref()).as_str() {
            "idref" => itemref.idref = attr_value(&a.value),
            "linear" => itemref.linear = !attr_value(&a.value).eq_ignore_ascii_case("no"),
            _ => {}
        }
    }
    pkg.spine.push(itemref);
}

/// 元素/属性 local name：剥 `dc:`/`opf:` 等前缀 + 小写归一（toc.rs 复用）。
pub(crate) fn local(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let local = s.rsplit(':').next().unwrap_or(&s);
    local.to_ascii_lowercase()
}

/// 属性值：字节 → String（XML 实体反转义；畸形值原样保留）。
pub(crate) fn attr_value(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    match unescape(&s) {
        Ok(v) => v.into_owned(),
        Err(_) => s.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPF3: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Sample &amp; Book</dc:title>
    <dc:creator>Alice</dc:creator>
    <dc:creator>Bob</dc:creator>
    <dc:language>zh</dc:language>
    <dc:description>demo</dc:description>
    <meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="c1" href="Text/ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="c2" href="Text/ch2.xhtml" media-type="application/xhtml+xml"/>
    <item id="cover" href="Images/cover.png" media-type="image/png" properties="cover-image"/>
    <item id="css" href="Styles/main.css" media-type="text/css"/>
  </manifest>
  <spine>
    <itemref idref="c1"/>
    <itemref idref="c2"/>
  </spine>
</package>
"#;

    #[test]
    fn parses_opf3_package() {
        let pkg = parse(OPF3.as_bytes()).expect("parses");
        assert_eq!(pkg.title.as_deref(), Some("Sample & Book"), "实体须反转义");
        assert_eq!(pkg.authors, vec!["Alice", "Bob"]);
        assert_eq!(pkg.language.as_deref(), Some("zh"));
        assert_eq!(pkg.description.as_deref(), Some("demo"));
        assert_eq!(pkg.items.len(), 5);
        assert_eq!(pkg.spine.len(), 2);
        assert!(pkg.spine.iter().all(|s| s.linear));
        let nav = pkg.items.iter().find(|i| i.id == "nav").expect("nav item");
        assert!(nav.properties.contains(&"nav".to_string()));
        let cover = pkg
            .items
            .iter()
            .find(|i| i.properties.contains(&"cover-image".to_string()))
            .expect("cover item");
        assert_eq!(cover.href, "Images/cover.png");
        assert!(pkg.cover_id.is_none(), "EPUB3 无 meta name=cover");
    }

    #[test]
    fn parses_opf2_ncx_and_cover_meta() {
        let opf2 = r#"<?xml version="1.0"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="uid">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Old Book</dc:title>
    <dc:language>en</dc:language>
    <meta name="cover" content="img1"/>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx"/>
    <item id="img1" href="cover.png" media-type="image/png"/>
    <item id="c1" href="ch1.htm" media-type="text/html"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="c1"/>
  </spine>
</package>
"#;
        let pkg = parse(opf2.as_bytes()).expect("parses");
        assert_eq!(pkg.title.as_deref(), Some("Old Book"));
        assert_eq!(pkg.cover_id.as_deref(), Some("img1"), "EPUB2 meta cover");
        assert_eq!(pkg.toc_id.as_deref(), Some("ncx"));
        assert_eq!(pkg.spine.len(), 1);
    }

    #[test]
    fn parses_self_closed_itemref_and_linear_no() {
        let opf = r#"<package version="3.0"><manifest>
<item id="c1" href="a.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="b.xhtml" media-type="application/xhtml+xml"/>
</manifest><spine>
<itemref idref="c1"/><itemref idref="c2" linear="no"/>
</spine></package>"#;
        let pkg = parse(opf.as_bytes()).expect("parses");
        assert_eq!(pkg.spine.len(), 2);
        assert!(pkg.spine[0].linear);
        assert!(!pkg.spine[1].linear, "linear=no 必须解析为 false");
    }

    #[test]
    fn rejects_malformed_xml() {
        // quick-xml 对"未闭合就 EOF"不报错（流式语义，结构缺失由 spine
        // 空判定兜底）；end tag 不匹配才报错
        let err = parse(b"<package></pkg>").expect_err("malformed rejected");
        assert!(err.to_string().contains("OPF 解析失败"), "{err}");
    }

    #[test]
    fn rootfile_and_encryption() {
        let container = br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;
        assert_eq!(
            rootfile_path(container).as_deref(),
            Some("OEBPS/content.opf")
        );
        assert_eq!(rootfile_path(b"<container/>"), None, "无 rootfile");

        let enc = br#"<?xml version="1.0"?>
<encryption xmlns="urn:oasis:names:tc:opendocument:xmlns:container"
            xmlns:enc="http://www.w3.org/2001/04/xmlenc#">
  <enc:EncryptedData>
    <enc:EncryptionMethod Algorithm="http://www.idpf.org/2008/embedding"/>
    <enc:CipherData><enc:CipherReference URI="OEBPS/Fonts/main.otf"/></enc:CipherData>
  </enc:EncryptedData>
  <enc:EncryptedData>
    <enc:EncryptionMethod Algorithm="http://www.w3.org/2001/04/xmlenc#aes256-cbc"/>
    <enc:CipherData><enc:CipherReference URI="OEBPS/Text/ch1.xhtml"/></enc:CipherData>
  </enc:EncryptedData>
</encryption>"#;
        let info = parse_encryption(enc).expect("parses");
        assert!(info.is_drm("OEBPS/Text/ch1.xhtml"), "非字体算法 = DRM");
        assert!(!info.is_drm("OEBPS/Fonts/main.otf"), "字体混淆不是 DRM");
        // 字体混淆条目下标单独记（第 0 条 EncryptedData 是 IDPF 字体算法）
        assert_eq!(info.font_algo_idx, vec![0]);
        assert_eq!(info.resources.len(), 2);
        assert!(!info.is_drm("nope.xhtml"));
    }

    #[test]
    fn encryption_parse_error_is_reported() {
        let err = parse_encryption(b"<encryption></enc>").expect_err("malformed");
        assert!(err.to_string().contains("encryption.xml"), "{err}");
    }
}
