//! pdf 前端行为：书签分章、字号聚类标题、代码块、断词/连字、CJK 空格纪律、
//! 噪音剔除、XY-cut 阅读顺序、表格降级、扫描版拒绝、probe 识别面
//!（30-frontends.md「pdf 前端」；阈值口径 10-contracts.md「pdf 前端」）。

use std::sync::Arc;

use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::error::WarningCode;
use trans_epub_contract::source::Source;
use trans_epub_contract::testing::MemVfs;
use trans_epub_core::Converter;

use crate::support::{FIXTURES, convert_config, try_convert, utf8};

fn pdf_source(dir: &str) -> Source {
    let vfs = MemVfs::from_dir(format!("{FIXTURES}/{dir}")).expect("fixture dir readable");
    Source::Vfs(Arc::new(vfs))
}

fn convert_pdf(dir: &str) -> trans_epub_contract::writer::BuildOutput {
    try_convert(dir).expect("pdf conversion succeeds")
}

#[test]
fn probe_matches_bookmarked_pdf() {
    let matched = Converter::new().probe(&pdf_source("pdf/golden"), &ResolvedConfig::default());
    assert_eq!(matched.len(), 1, "只允许 pdf 前端命中: {matched:?}");
    let (name, outline) = &matched[0];
    assert_eq!(name, "pdf");
    assert_eq!(outline.kind, "pdf");
    // 书签顶层 = 两章；第一章带 h2 子节点
    assert_eq!(outline.items.len(), 3, "{:?}", outline.items);
    assert_eq!(outline.items[0].title, "The TransEpub Sample Manual");
    assert_eq!(outline.items[1].title, "Second Chapter");
    assert_eq!(outline.items[2].title, "Appendix Reference");
    assert!(
        outline.items[0]
            .children
            .iter()
            .any(|c| c.title == "Getting Started"),
        "{:?}",
        outline.items[0].children
    );
}

#[test]
fn probe_rejects_multiple_pdfs() {
    let matched = Converter::new().probe(&pdf_source("pdf/multi"), &ResolvedConfig::default());
    assert!(matched.is_empty(), "0 或 ≥2 个 .pdf 不认: {matched:?}");
}

#[test]
fn bookmarked_pdf_splits_chapters_with_headings() {
    let output = convert_pdf("pdf/golden");
    assert_eq!(output.report.stats.chapters, 3, "书签顶层项 = 章");

    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    // 字号聚类标题：h1（20pt）/ h2（14pt）/ h3（11.5pt）
    assert!(ch1.contains("<h1 id=\""), "{ch1}");
    assert!(ch1.contains(">Getting Started</h2>"), "{ch1}");
    assert!(ch1.contains(">Usage</h3>"), "{ch1}");
    // 代码块（Consolas 等宽聚类）
    assert!(
        ch1.contains("<pre><code>let book = trans_epub::convert"),
        "{ch1}"
    );
    // 断词合并（docu-mentation 跨行）与连字规范化（ﬁne → fine）
    let plain = crate::support::plain_text(&ch1);
    assert!(plain.contains("documentation"), "{plain}");
    assert!(plain.contains("Ligatures fine flow affix"), "{plain}");
    // URI 链接原样保留；GoTo 链接解析为同章锚点
    assert!(
        ch1.contains(r#"<a href="https://github.com/MNFConde/trans-epub">"#),
        "{ch1}"
    );
    assert!(
        ch1.contains(r##"<a href="#getting-started">Getting Started </a>"##),
        "GoTo 应解析为标题 slug 锚点（链接 quad 含尾随空格）: {ch1}"
    );
    // 嵌入图重渲染入 assets
    assert!(ch1.contains("img-000-000"), "嵌入图应入章节页: {ch1}");

    // 页眉页脚跨页剔除（3 页 ≥ 3 阈值）
    assert!(
        !plain.contains("TransEpub Fixture Header"),
        "页眉应被剔除: {plain}"
    );
    assert!(!plain.contains("— 1 —"), "页码应被剔除: {plain}");
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::PdfNoiseStripped),
        "{:?}",
        output.report.warnings
    );
}

#[test]
fn table_area_falls_back_to_screenshot_with_warning() {
    let output = convert_pdf("pdf/stress");
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::PdfTableSkipped),
        "{:?}",
        output.report.warnings
    );
    // 区域截图 + 嵌入图都进章节页（魔数嗅探定 .png 输出名）
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(ch1.contains("img-"), "区域截图应入章节页: {ch1}");
    // 印刷尺寸规格（50-writer.md）：figure.pdf-fig 包裹 + width/height 属性
    assert!(
        ch1.contains("<figure class=\"pdf-fig\"><img src=\"")
            && ch1.contains("width=\"")
            && ch1.contains("height=\""),
        "图片应包 figure.pdf-fig 并带印刷尺寸属性: {ch1}"
    );
}

#[test]
fn zh_book_keeps_cjk_space_discipline() {
    let output = convert_pdf("pdf/zh");
    let ch1 = crate::support::plain_text(&utf8("OEBPS/Text/ch00001.xhtml", &output));
    // CJK 之间不得插入假空格
    assert!(ch1.contains("中文排版没有词间空格"), "{ch1}");
    assert!(ch1.contains("不得按西文逻辑插入假空格"), "{ch1}");
    // 内嵌 CJK 正文原样（第二章：书签分章生效）
    assert!(
        output.report.stats.chapters == 2,
        "{}",
        output.report.stats.chapters
    );
    let ch2 = crate::support::plain_text(&utf8("OEBPS/Text/ch00002.xhtml", &output));
    assert!(ch2.contains("你好，世界"), "{ch2}");
    assert!(ch1.contains("let x = 1;"), "{ch1}");
    // CJK 段落跨行拼接不补空格
    assert!(!ch1.contains("空格 ，"), "{ch1}");
}

#[test]
fn garbled_text_warns_but_does_not_abort() {
    // 非内嵌 CID 字体（STSong）提取乱码 → 提取层剔除 + 容忍轨 warning，
    // 不静默也不中止（10-contracts「乱码防线」剔除制）
    let output = convert_pdf("pdf/garbled");
    assert!(
        output
            .report
            .warnings
            .iter()
            .any(|w| w.code == WarningCode::PdfGarbledText),
        "{:?}",
        output.report.warnings
    );
    // 剔除制：正文不得残留 U+FFFD / 私用区字形（读者原本会见到豆腐块）
    for (name, _, data) in crate::support::zip_entries(&output) {
        if name.starts_with("OEBPS/Text/") && name.ends_with(".xhtml") {
            let s = String::from_utf8(data).expect("utf-8 chapter");
            assert!(!s.contains('\u{FFFD}'), "{name} 残留 U+FFFD");
            assert!(
                !s.chars().any(|c| matches!(c as u32, 0xE000..=0xF8FF)),
                "{name} 残留私用区字形"
            );
        }
    }
}

#[test]
fn image_only_pdf_is_rejected_as_scanned() {
    let err = try_convert("pdf/scan").expect_err("扫描版必须走致命轨");
    let msg = err.to_string();
    assert!(msg.contains("扫描版"), "{msg}");
}

#[test]
fn bookmarkless_pdf_falls_back_to_single_chapter() {
    // 无书签 PDF：outline 为空 → 退化为以文件名命题的单章
    let output = convert_pdf("pdf/nobm");
    assert_eq!(output.report.stats.chapters, 1, "空 outline 应回退单章");
    let ch1 = crate::support::plain_text(&utf8("OEBPS/Text/ch00001.xhtml", &output));
    assert!(ch1.contains("no outline entries at all"), "{ch1}");
}

#[test]
fn config_metadata_wins_over_embedded_pdf_metadata() {
    // pdf 特有优先级（10-contracts「元数据优先级」）：配置非空 > 内嵌元数据 > stem
    let mut config = ResolvedConfig::default();
    config.book.title = Some("配置书名优先".into());
    config.book.authors = vec!["配置作者".into()];
    config.book.description = Some("配置描述".into());
    let opf = utf8("OEBPS/content.opf", &convert_config("pdf/nobm", config));
    assert!(opf.contains("<dc:title>配置书名优先</dc:title>"), "{opf}");
    assert!(opf.contains("<dc:creator>配置作者</dc:creator>"), "{opf}");
    assert!(
        opf.contains("<dc:description>配置描述</dc:description>"),
        "{opf}"
    );
}

#[test]
fn metadata_fallback_skips_reportlab_placeholders() {
    // 回落链：nobm 内嵌 title/author/subject 全是 reportlab 占位串 →
    // title 落文件名 stem，占位 author/subject 不得透传进 OPF
    let opf = utf8("OEBPS/content.opf", &convert_pdf("pdf/nobm"));
    assert!(opf.contains("<dc:title>nobm</dc:title>"), "{opf}");
    assert!(!opf.contains("(anonymous)"), "{opf}");
    assert!(!opf.contains("(unspecified)"), "{opf}");
}

#[test]
fn xy_cut_orders_columns_left_before_right() {
    let output = convert_pdf("pdf/cols");
    let ch1 = crate::support::plain_text(&utf8("OEBPS/Text/ch00001.xhtml", &output));
    let left_last = ch1
        .rfind("Left column item 2")
        .expect("left column text present");
    let right_first = ch1
        .find("Right column item 1.")
        .expect("right column text present");
    assert!(
        left_last < right_first,
        "XY-cut 应左栏整体先于右栏（左栏尾 {left_last} vs 右栏首 {right_first}）"
    );
}

#[test]
fn extracted_images_become_sniffed_assets() {
    let output = convert_pdf("pdf/golden");
    let manifest = utf8("OEBPS/content.opf", &output);
    assert!(
        manifest.contains("media-type=\"image/png\""),
        "嵌入图应经魔数嗅探注册为 png: {manifest}"
    );
}

#[test]
fn decor_regions_filtered_but_content_kept() {
    // 装饰过滤（10-contracts「图形区域装饰过滤」）：灰底框/水印不截图、
    // 文字照常提取；章级页眉走噪音桶口径剔除
    let output = convert_pdf("pdf/decor");
    let codes: Vec<_> = output.report.warnings.iter().map(|w| w.code).collect();
    assert!(codes.contains(&WarningCode::PdfDecorSkipped), "{codes:?}");
    assert!(
        !codes.contains(&WarningCode::PdfTableSkipped),
        "灰底框不应判表格: {codes:?}"
    );
    assert!(
        !codes.contains(&WarningCode::PdfVectorRasterized),
        "水印不应判矢量: {codes:?}"
    );
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    assert!(
        ch1.contains("<pre><code>let book = trans_epub::convert"),
        "灰底代码框文字应按等宽聚类成码块: {ch1}"
    );
    assert!(!ch1.contains("img-"), "装饰剔除后章节不应有截图: {ch1}");
    let plain = crate::support::plain_text(&ch1);
    assert!(plain.contains("selectable text"), "摘要框正文保留: {plain}");
    assert!(
        !plain.contains("Running Head"),
        "章级页眉应被桶口径剔除: {plain}"
    );
}

#[test]
fn machine_translated_bold_headings_detected_below_size_tiers() {
    // 粗体层（10-contracts 结构重建「粗体层」）：mt 夹具小节标题与正文同号
    //（10.5pt 粗体）——字号聚类只有 20pt 章题一档，粗体独立短行按上下行距
    // 判 h2；粗体题注（Figure 前缀）与紧贴正文的 NOTE 标签不是标题
    let output = convert_pdf("pdf/mt");
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    for head in ["Deadlock", "Livelock", "Determining Concurrency Safety"] {
        assert!(
            ch1.contains(&format!(">{head}</h2>")),
            "机翻拉平字号的小节标题应出 h2: {head}\n{ch1}"
        );
    }
    assert!(
        !ch1.contains("Figure 1-1 Timing demonstration of a deadlock</h"),
        "粗体题注不是标题: {ch1}"
    );
    assert!(
        !ch1.contains(">NOTE</h"),
        "紧贴正文的粗体标签不是标题: {ch1}"
    );
    let plain = crate::support::plain_text(&ch1);
    assert!(
        plain.contains("Figure 1-1 Timing demonstration") && plain.contains("NOTE"),
        "{plain}"
    );
    assert!(
        plain.contains("Closing body paragraph keeps the chapter complete."),
        "{plain}"
    );
}

#[test]
fn alternating_section_footers_stripped_by_position_series() {
    // 噪音剔除第三路（10-contracts「噪音剔除」位置系列）：foot 夹具 recto
    // 节名随页段变（各 2 页）、verso 章名 6/12 页、页码独立成行——文本两路
    // 全不达线，只有"全书同奇偶最外沿行组"位置系列能剔；正文一行不少
    let output = convert_pdf("pdf/foot");
    let codes: Vec<_> = output.report.warnings.iter().map(|w| w.code).collect();
    assert!(codes.contains(&WarningCode::PdfNoiseStripped), "{codes:?}");
    let plain = crate::support::plain_text(&utf8("OEBPS/Text/ch00001.xhtml", &output));
    for foot in [
        "Section Alpha",
        "Section Beta",
        "Section Gamma",
        "Chapter One",
    ] {
        assert!(
            !plain.contains(foot),
            "{foot} 是运行页脚，应被位置系列剔除: {plain}"
        );
    }
    for n in 1..=12 {
        assert!(
            plain.contains(&format!("Page {n} body text")),
            "第 {n} 页正文须完整在流: {plain}"
        );
    }
}

#[test]
fn junk_images_and_backdrop_boxes_filtered_but_real_figure_kept() {
    // 非内容图形过滤（10-contracts「嵌入图过滤」+「装饰过滤」①②③）：
    // 微型位图（16×16 圆点/24×16 页码条）、细长文字条带（288×24）走高度
    // 判据剔除；中灰实心文字框走字符覆盖判据不截图、正文照常提取；浅底
    // 描边空壳走空壳判据；高度线之上的 40×40pt 真插图必须保留（防过杀）。
    // 全部剔除量合并 pdf-decor-skipped 单条汇总。
    let output = convert_pdf("pdf/junk");
    let decor: Vec<_> = output
        .report
        .warnings
        .iter()
        .filter(|w| w.code == WarningCode::PdfDecorSkipped)
        .collect();
    assert_eq!(
        decor.len(),
        1,
        "剔除量合并单条汇总: {:?}",
        output.report.warnings
    );
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    let figs = ch1.matches("<figure").count();
    assert_eq!(figs, 1, "只应剩 40×40pt 真插图: {ch1}");
    assert!(
        ch1.contains("width=\"40\" height=\"40\""),
        "真插图按印刷尺寸输出: {ch1}"
    );
    let plain = crate::support::plain_text(&ch1);
    assert!(
        plain.contains("must stay in the flow"),
        "实心文字框正文照常提取: {plain}"
    );
}

#[test]
fn overlay_shell_flows_card_single_figure_table_rows_excluded() {
    // 区域与正文互斥（10-contracts「区域与正文互斥」①②③④，2026-11-02）：
    // ①0.25pt 细边框壳——painted 只有边框圈，判据⑤剔整壳，壳内文字照常
    // 出正文（Go 讽刺框图文双份的回归钉）；②近全浅色卡底位图 + 发丝线
    // 圆圈——图像块降级不提空卡资产，圆圈恰成一个区域截图；③紧贴题注的
    // 表格——题注在正文、表行不双份（OSTEP 表4.1 的回归钉）。
    let output = convert_pdf("pdf/overlay");
    let ch1 = utf8("OEBPS/Text/ch00001.xhtml", &output);
    // ①边框壳：文字在正文、不产 figure
    let plain = crate::support::plain_text(&ch1);
    assert!(
        plain.contains("must stay in the flow"),
        "边框壳文字照常提取: {plain}"
    );
    // ②+③ 卡片区域 + 表格区域恰两 figure；空卡资产不得单独出现
    let figs = ch1.matches("<figure").count();
    assert_eq!(figs, 2, "卡+表各一个 figure: {ch1}");
    // ③题注在正文、表行文字不双份
    assert!(plain.contains("Table 9.9"), "题注留在正文: {plain}");
    assert!(
        !plain.contains("zk-run"),
        "表行文字剔除（图文双份钉）: {plain}"
    );
    assert!(!plain.contains("yk-done"), "表行文字剔除: {plain}");
}

#[test]
fn bridged_shell_keeps_body_lines_in_flow() {
    // 墨迹核心防线（10-contracts「区域与正文互斥」）：overlay 第 4 页浅灰斜向
    // 色带把 0.25pt 壳框与下方两行满宽正文桥成一个组件——核心 = 壳框，两行
    // 正文必须留在流（允许同时出现在截图里：桥接区重复可删、丢失不可恢复）；
    // 壳内行仍只在截图
    let output = convert_pdf("pdf/overlay");
    let ch2 = utf8("OEBPS/Text/ch00002.xhtml", &output);
    let plain = crate::support::plain_text(&ch2);
    assert!(
        plain.contains("The first body line below the shell must stay in the flow"),
        "框下第一行正文不得被剔丢: {plain}"
    );
    assert!(
        plain.contains("The second body line below the shell is prose too"),
        "框下第二行正文不得被剔丢: {plain}"
    );
    assert!(
        !plain.contains("Shell interior line stays only in the screenshot"),
        "壳内行以截图为唯一呈现: {plain}"
    );
    assert_eq!(
        ch2.matches("<figure").count(),
        1,
        "桥接组件一张 figure: {ch2}"
    );
}
