//! epub 前端行为：probe 判定面、DRM/字体混淆双轨、单章跳过、linear="no"，
//! zip 毒例（穿越/重名/超限/炸弹/截断）、nav/ncx 双 toc、dc:* 元数据、
//! 资产 Missing 分轨、SVG 包裹图像改写（30-frontends.md「epub 前端」；
//! 阈值口径 10-contracts.md「epub 前端」）。

use std::sync::Arc;

use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::error::WarningCode;
use trans_epub_contract::source::Source;
use trans_epub_contract::testing::MemVfs;
use trans_epub_core::Converter;

use crate::support::{FIXTURES, try_convert, utf8, zip_entries};

fn epub_source(dir: &str) -> Source {
    let vfs = MemVfs::from_dir(format!("{FIXTURES}/{dir}")).expect("fixture dir readable");
    Source::Vfs(Arc::new(vfs))
}

fn convert_epub(dir: &str) -> trans_epub_contract::writer::BuildOutput {
    try_convert(dir).expect("epub conversion succeeds")
}

fn has_warning(output: &trans_epub_contract::writer::BuildOutput, code: WarningCode) -> bool {
    output.report.warnings.iter().any(|w| w.code == code)
}

// ---------------------------------------------------------------------------
// probe 判定面
// ---------------------------------------------------------------------------

#[test]
fn probe_matches_epub_with_toc_outline() {
    let matched = Converter::new().probe(&epub_source("epub/golden"), &ResolvedConfig::default());
    assert_eq!(matched.len(), 1, "只允许 epub 前端命中: {matched:?}");
    let (name, outline) = &matched[0];
    assert_eq!(name, "epub");
    assert_eq!(outline.kind, "epub");
    // nav 顶层两项；Chapter Two 带嵌套子条目 Chapter Three
    assert_eq!(outline.items.len(), 2, "{:?}", outline.items);
    assert_eq!(outline.items[0].title, "Chapter One");
    assert_eq!(outline.items[1].title, "Chapter Two");
    assert_eq!(outline.items[1].children.len(), 1);
    assert_eq!(outline.items[1].children[0].title, "Chapter Three");
    assert!(outline.warnings.is_empty());
}

#[test]
fn probe_rejects_multiple_epubs() {
    let matched = Converter::new().probe(&epub_source("epub/multi"), &ResolvedConfig::default());
    assert!(matched.is_empty(), "0 或 ≥2 个 .epub 不认: {matched:?}");
}

#[test]
fn probe_no_match_without_container_xml() {
    // zip 可读但无 container.xml：不是 EPUB（唯一 NoMatch 分支）
    let matched = Converter::new().probe(
        &epub_source("epub/poison/no-container"),
        &ResolvedConfig::default(),
    );
    assert!(matched.is_empty(), "{matched:?}");
}

// ---------------------------------------------------------------------------
// golden：清洗 / 资产 / 元数据 / 跨章链接 / nav
// ---------------------------------------------------------------------------

#[test]
fn converts_golden_with_full_loss_cleaning() {
    let output = convert_epub("epub/golden");
    assert_eq!(output.report.stats.chapters, 3, "spine 顺序即书序");
    // 资产：cover + a.png + c.svg 全 Owned；css 不登记（全丢口径）
    assert_eq!(
        output.report.stats.assets_embedded, 3,
        "{:?}",
        output.report.stats
    );
    assert_eq!(output.report.stats.assets_missing, 0);
    assert!(
        output.report.warnings.is_empty(),
        "{:?}",
        output.report.warnings
    );

    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    // 全丢清洗：head/style/事件属性/epub:type 不进产物
    assert!(!ch1.contains("epub:type"), "{ch1}");
    assert!(!ch1.contains("margin-top"), "{ch1}");
    assert!(!ch1.contains("onclick"), "{ch1}");
    assert!(!ch1.contains("rebeccapurple"), "{ch1}");
    assert!(!ch1.contains("alert"), "{ch1}");
    // 语义层存活：class / 跨章链接改写为书内路径 + 锚点
    assert!(ch1.contains(r#"class="lead""#), "{ch1}");
    assert!(ch1.contains(r#"href="ch00002.xhtml#sec""#), "{ch1}");

    let ch2 = utf8("OEBPS/Text/ch00002.xhtml", &output);
    assert!(ch2.contains("id=\"sec\""), "{ch2}");
    assert!(ch2.contains("language-rust"), "{ch2}");
    assert!(ch2.contains(r#"href="ch00001.xhtml""#), "{ch2}");
}

#[test]
fn golden_nav_and_cover_and_meta() {
    let output = convert_epub("epub/golden");
    // nav：三条目 + 嵌套
    let nav = utf8("OEBPS/nav.xhtml", &output);
    assert!(nav.contains("Chapter One"), "{nav}");
    assert!(nav.contains("Chapter Two"), "{nav}");
    assert!(nav.contains("Chapter Three"), "{nav}");
    assert!(nav.contains("ch00002.xhtml"), "{nav}");
    assert!(nav.contains("ch00003.xhtml"), "{nav}");
    // 资产入包：a.png / c.svg（引用驱动）+ cover.png（封面判定）
    let entries = zip_entries(&output);
    let names: Vec<&str> = entries.iter().map(|(n, _, _)| n.as_str()).collect();
    for wanted in [
        "OEBPS/Images/a.png",
        "OEBPS/Images/c.svg",
        "OEBPS/Images/cover.png",
    ] {
        assert!(names.contains(&wanted), "{wanted:?} 不在包内: {names:?}");
    }
    assert!(
        utf8("OEBPS/content.opf", &output).contains("<dc:title>Sample EPUB Book</dc:title>"),
        "dc:title 源内优先"
    );
}

#[test]
fn converts_epub2_ncx_only() {
    let output = convert_epub("epub/ep2/ncx-only");
    assert_eq!(output.report.stats.chapters, 2);
    assert_eq!(output.report.stats.assets_embedded, 1, "EPUB2 meta cover");
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(ch1.contains("Page One"), "{ch1}");
    // ncx 嵌套条目（实体反转义后 Deep & Nested）+ EPUB2 meta cover
    let nav = utf8("OEBPS/nav.xhtml", &output);
    assert!(nav.contains("Page One"), "{nav}");
    assert!(nav.contains("Page Two"), "{nav}");
    assert!(nav.contains("Deep &amp; Nested"), "{nav}");
    let ch2 = utf8("OEBPS/Text/ch00002.xhtml", &output);
    assert!(ch2.contains("Deep"), "{ch2}");
    assert!(
        utf8("OEBPS/content.opf", &output).contains("<dc:title>Legacy EPUB2</dc:title>"),
        "EPUB2 meta cover 与 dc:title"
    );
}

// ---------------------------------------------------------------------------
// 失败双轨：DRM / 字体混淆 / 结构缺失 / 单章跳过 / linear
// ---------------------------------------------------------------------------

#[test]
fn drm_on_spine_document_is_fatal() {
    let err = try_convert("epub/drm/drm").expect_err("DRM fatal");
    assert!(err.to_string().contains("DRM"), "{err}");
    assert!(err.to_string().contains("ch1.xhtml"), "{err}");
}

#[test]
fn font_obfuscation_passes_without_font_assets() {
    let output = convert_epub("epub/drm/font-obf");
    assert_eq!(output.report.stats.chapters, 1);
    assert_eq!(
        output.report.stats.assets_embedded, 0,
        "字体不登记（全丢口径）"
    );
    assert!(!has_warning(&output, WarningCode::EpubAssetMissing));
}

#[test]
fn missing_opf_is_fatal() {
    let err = try_convert("epub/poison/no-opf").expect_err("OPF missing fatal");
    assert!(err.to_string().contains("缺失或无法解析"), "{err}");
}

#[test]
fn empty_spine_is_fatal() {
    let err = try_convert("epub/poison/no-spine").expect_err("empty spine fatal");
    assert!(err.to_string().contains("spine 为空"), "{err}");
}

#[test]
fn missing_chapter_is_warning_skip() {
    let output = convert_epub("epub/poison/missing-chapter");
    assert_eq!(output.report.stats.chapters, 1, "ch2 缺失跳过，ch1 照常");
    assert!(
        has_warning(&output, WarningCode::EpubChapterSkipped),
        "{:?}",
        output.report.warnings
    );
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(ch1.contains("Only One"), "{ch1}");
}

#[test]
fn all_chapters_missing_is_fatal() {
    let err = try_convert("epub/poison/all-missing").expect_err("all missing fatal");
    assert!(err.to_string().contains("全部章节解析失败"), "{err}");
}

#[test]
fn linear_no_is_skipped_with_summary() {
    let output = convert_epub("epub/poison/linear");
    assert_eq!(output.report.stats.chapters, 1, "linear=no 不进正文流");
    assert!(
        has_warning(&output, WarningCode::EpubLinearSkipped),
        "{:?}",
        output.report.warnings
    );
}

#[test]
fn missing_asset_is_missing_with_warning() {
    let output = convert_epub("epub/poison/missing-asset");
    assert_eq!(output.report.stats.assets_missing, 1);
    assert!(
        has_warning(&output, WarningCode::EpubAssetMissing),
        "{:?}",
        output.report.warnings
    );
    // img 降级为 alt 文本占位（svg image 分轨剥 href，本例是 img）
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(ch1.contains("missing image"), "{ch1}");
}

// ---------------------------------------------------------------------------
// zip 毒例：准入层与兜底层
// ---------------------------------------------------------------------------

fn assert_fatal(dir: &str, needle: &str) {
    let err = try_convert(dir).expect_err("fatal expected");
    assert!(
        err.to_string().contains(needle),
        "expect {needle:?} in: {err}"
    );
}

#[test]
fn zip_slip_entry_is_fatal() {
    assert_fatal("epub/poison/slip", "条目名非法");
}

#[test]
fn duplicate_entry_names_are_deduped_by_zip_crate() {
    // zip 7.x central directory 以名字为键（IndexMap）解析即去重——重名
    // 毒例不致命，转换以单一幸存条目继续（实测钉，防 zip crate 行为回归）
    let output = convert_epub("epub/poison/dup");
    assert_eq!(output.report.stats.chapters, 1);
}

#[test]
fn entry_count_overflow_is_fatal() {
    assert_fatal("epub/poison/toomany", "条目数超限");
}

#[test]
fn streaming_quota_catches_lying_declaration() {
    // bomb：声明 100MiB 骗过准入层，实际解压 300MiB > 256MiB 兜底限额
    assert_fatal("epub/poison/bomb", "解压累计超限");
}

#[test]
fn truncated_zip_is_fatal() {
    assert_fatal("epub/poison/truncated", "容器解析失败");
}

#[test]
fn svg_wrapped_image_is_registered_and_rewritten() {
    // golden 的 svg <image href> 走 link-rewrite 扩面：资产入包、无
    // LinkUnresolved（源相对引用与改写产物同形，观测面 = 入包 + 零警告）
    let output = convert_epub("epub/golden");
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(ch1.contains("<image"), "{ch1}");
    assert!(
        !output
            .report
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::LinkUnresolved),
        "{:?}",
        output.report.warnings
    );
}

// ---------------------------------------------------------------------------
// dogfood：六本自产 golden 产物喂回 epub 前端（回归 + 健壮性冒烟）
// ---------------------------------------------------------------------------

#[test]
fn dogfood_own_golden_outputs_round_trip() {
    use crate::support::{GOLDEN, convert_vfs};

    for name in ["flat", "mdbook", "single", "tree", "pdf", "web"] {
        // from_dir 对单文件路径 = 单文件 Vfs（恰好一个 .epub，probe 命中）
        let vfs = MemVfs::from_dir(format!("{GOLDEN}/{name}.epub"))
            .unwrap_or_else(|e| panic!("golden {name} readable: {e}"));
        let output = convert_vfs(vfs, ResolvedConfig::default());
        assert!(
            output.report.stats.chapters >= 1,
            "dogfood {name}: chapters = {}",
            output.report.stats.chapters
        );
        assert!(
            !has_warning(&output, WarningCode::EpubChapterSkipped),
            "dogfood {name}: 自产产物不应有坏章: {:?}",
            output.report.warnings
        );
    }
}
