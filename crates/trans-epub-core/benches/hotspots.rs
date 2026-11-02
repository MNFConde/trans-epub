//! 热点微基准（criterion；纪律见 docs/testing/organization.md「微基准
//! 纪律」）：四个热点——ttf 子集化、XY-cut 阅读顺序、图形过滤判据、
//! MD→HTML。输入全部 crate 内语料或确定性内存构造，不碰 I/O 与网络。
//! 基线数字与机器相关不入库；跑法 `cargo bench -p trans-epub-core`。

use std::sync::LazyLock;

use criterion::{BatchSize, Criterion, black_box, criterion_group, criterion_main};
use trans_epub_core::contract::config::MarkdownCfg;
use trans_epub_core::frontends::md::render_markdown;
use trans_epub_core::frontends::pdf::{
    DocStats, PageSlice, RawChar, RawLine, Region, RegionKind, filter_decor, order_slice,
};
use trans_epub_core::ttf::{rename_family, subset_to_chars};

/// 实际随字体内嵌的 Mono 正体（~6MB，与单测同源）。
const FONT: &[u8] = include_bytes!("../assets/fonts/TransEpubMono-Regular.subset.ttf");
/// 常用汉字表（每行一字，8105 字）。
const HANZI: &str = include_str!("../assets/fonts/hanzi-8105.txt");
/// CommonMark 0.31.2 spec 批测语料（652 例）。
const SPEC_JSON: &str = include_str!("../tests/fixtures/commonmark-spec-0.31.2.json");

/// MD→HTML 语料：spec 全部 markdown 字段拼接后重复至 ~1MB（确定性）。
static MD_CORPUS: LazyLock<String> = LazyLock::new(|| {
    let spec: serde_json::Value = serde_json::from_str(SPEC_JSON).expect("spec json parses");
    let base = spec
        .as_array()
        .expect("spec is array")
        .iter()
        .filter_map(|e| e["markdown"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut out = String::new();
    while out.len() < 1_000_000 {
        out.push_str(&base);
        out.push_str("\n\n");
    }
    out
});

fn bench_ttf(c: &mut Criterion) {
    let hanzi_2000: String = HANZI.chars().take(2000).collect();
    c.bench_function("ttf/subset_hanzi_8105", |b| {
        b.iter(|| black_box(subset_to_chars(black_box(FONT), black_box(HANZI))))
    });
    c.bench_function("ttf/subset_hanzi_2000", |b| {
        b.iter(|| black_box(subset_to_chars(black_box(FONT), black_box(&hanzi_2000))))
    });
    c.bench_function("ttf/rename_family", |b| {
        b.iter(|| {
            black_box(rename_family(
                black_box(FONT),
                "TransEpub Mono",
                "TransEpub Mono Regular",
                "TransEpubMono-Regular",
                "bench notice",
            ))
        })
    });
}

/// 双栏页：每行左右两段各 40 字符，y 递增——XY-cut 纵切一列后横切逐行。
fn two_col_lines(rows: usize) -> Vec<RawLine> {
    (0..rows)
        .map(|r| {
            let mut chars = Vec::with_capacity(80);
            for col in 0..2 {
                let x0 = 40.0 + (col as f32) * 260.0;
                for i in 0..40 {
                    chars.push(RawChar {
                        ch: (b'a' + ((i + r) % 26) as u8) as char,
                        x: x0 + (i as f32) * 5.2,
                        w: 5.0,
                        size: 10.5,
                        mono: false,
                        bold: false,
                        link: None,
                    });
                }
            }
            RawLine {
                y: 80.0 + (r as f32) * 14.0,
                chars,
            }
        })
        .collect()
}

fn bench_xycut(c: &mut Criterion) {
    let lines = two_col_lines(120);
    let slice = PageSlice {
        lines: lines.iter().collect(),
        images: Vec::new(),
    };
    let stats = DocStats { body_size: 10.5 };
    c.bench_function("xycut/order_slice_two_col_120rows", |b| {
        b.iter(|| black_box(order_slice(black_box(&slice), &stats)))
    });
    // 10 页档：同型页循环调用（真实书一章的量级）
    c.bench_function("xycut/order_slice_10_pages", |b| {
        b.iter(|| {
            for _ in 0..10 {
                black_box(order_slice(&slice, &stats));
            }
        })
    });
}

/// 合成区域页：一密 Table（interior 高）+ 一稀 Vector 壳（ring 高）——
/// 判据⑤/去重/占比制的两向输入。
fn decor_pages(pages: usize) -> Vec<Vec<Region>> {
    (0..pages)
        .map(|_| {
            vec![
                Region {
                    rect: (40.0, 60.0, 300.0, 200.0),
                    core: (40.0, 60.0, 300.0, 200.0),
                    kind: RegionKind::Table,
                    png: Vec::new(),
                    light_frac: 0.2,
                    painted_frac: 0.6,
                    char_cov: 0.3,
                    ring_ratio: 0.1,
                    interior_frac: 0.7,
                    dark_frac: 0.4,
                    inner_ink_structs: 5,
                },
                Region {
                    rect: (320.0, 60.0, 560.0, 140.0),
                    core: (320.0, 60.0, 560.0, 140.0),
                    kind: RegionKind::Vector,
                    png: vec![0u8; 2048],
                    light_frac: 0.95,
                    painted_frac: 0.1,
                    char_cov: 0.0,
                    ring_ratio: 0.9,
                    interior_frac: 0.05,
                    dark_frac: 0.001,
                    inner_ink_structs: 0,
                },
            ]
        })
        .collect()
}

fn bench_decor(c: &mut Criterion) {
    c.bench_function("decor/filter_decor_10_pages", |b| {
        b.iter_batched(
            || decor_pages(10),
            |pages| black_box(filter_decor(pages, 10)),
            BatchSize::SmallInput,
        )
    });
    c.bench_function("decor/filter_decor_100_pages", |b| {
        b.iter_batched(
            || decor_pages(100),
            |pages| black_box(filter_decor(pages, 100)),
            BatchSize::SmallInput,
        )
    });
}

fn bench_md(c: &mut Criterion) {
    let cfg = MarkdownCfg::default();
    c.bench_function("md/render_markdown_1mb", |b| {
        b.iter(|| black_box(render_markdown(black_box(&MD_CORPUS), &cfg)))
    });
}

criterion_group!(benches, bench_ttf, bench_xycut, bench_decor, bench_md);
criterion_main!(benches);
