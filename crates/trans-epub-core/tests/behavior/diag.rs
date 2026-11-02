//! 维测日志通道（10-contracts「LoadEnv.diag」）：with_diag 装配后
//! per-pass 耗时行逐条推给 sink、序同 pass 链；diag 行与 warning
//! 通道互不相干（绝不进 BuildReport.warnings）；未装配照常出书。

use std::sync::{Arc, Mutex};

use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::progress::NoProgress;
use trans_epub_contract::source::Source;
use trans_epub_contract::testing::{MemVfs, MockFetcher};
use trans_epub_core::{Converter, Io};

use crate::support::{FIXTURES, zip_entries};

fn convert_diag(
    collected: Option<Arc<Mutex<Vec<String>>>>,
) -> trans_epub_contract::writer::BuildOutput {
    convert_diag_dir("flat", collected)
}

fn convert_diag_dir(
    dir: &str,
    collected: Option<Arc<Mutex<Vec<String>>>>,
) -> trans_epub_contract::writer::BuildOutput {
    let vfs = MemVfs::from_dir(format!("{FIXTURES}/{dir}")).expect("fixture dir readable");
    let mut converter = Converter::new();
    if let Some(lines) = collected.clone() {
        converter = converter.with_diag(Arc::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_string());
        }));
    }
    let io = Io {
        fetcher: Arc::new(MockFetcher::new()),
        progress: Arc::new(NoProgress),
    };
    converter
        .convert(&Source::Vfs(Arc::new(vfs)), &ResolvedConfig::default(), &io)
        .expect("conversion succeeds")
}

#[test]
fn diag_receives_pass_lines_in_chain_order() {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let output = convert_diag(Some(lines.clone()));
    let got = lines.lock().unwrap().clone();
    let names: Vec<&str> = got
        .iter()
        .filter(|l| l.starts_with("pass "))
        .map(|l| l.split(' ').nth(1).expect("pass 行带名字"))
        .collect();
    assert_eq!(
        names,
        vec![
            "asset-resolve",
            "link-rewrite",
            "highlight",
            "code-wrap",
            "fonts"
        ],
        "耗时行序同 pass 链: {got:?}"
    );
    for line in got.iter().filter(|l| l.starts_with("pass ")) {
        assert!(line.ends_with("ms"), "耗时行带 ms 后缀: {line}");
    }
    assert!(
        !output
            .report
            .warnings
            .iter()
            .any(|w| w.message.starts_with("pass ")),
        "diag 行不得进 warning 通道"
    );
}

#[test]
fn no_diag_sink_still_converts() {
    // None 装配零开销路径：不出错、照常出书
    let output = convert_diag(None);
    assert!(!zip_entries(&output).is_empty());
}

#[test]
fn pdf_noise_strip_decisions_reach_diag() {
    // golden 书每页有页眉/章名/页码：噪音剔除逐行进 diag（60-cli 职责 8
    // `noise-strip` 行型），warning 仍只汇总一条、不带逐行内容。
    let lines = Arc::new(Mutex::new(Vec::new()));
    let output = convert_diag_dir("pdf/golden", Some(lines.clone()));
    let got = lines.lock().unwrap().clone();
    let strips: Vec<&String> = got.iter().filter(|l| l.contains(" noise-strip ")).collect();
    assert!(
        strips.len() >= 3,
        "页眉/页码跨页剔除必有逐行 noise-strip 记录: {got:?}"
    );
    for line in &strips {
        assert!(
            line.starts_with("pdf p") && line.contains(" via ") && line.contains(" y="),
            "行型 = pdf p<N> noise-strip \"<pattern>\" y=<y> via <route>: {line}"
        );
    }
    assert!(
        output
            .report
            .warnings
            .iter()
            .all(|w| !w.message.contains("noise-strip")),
        "diag 行不得进 warning 通道"
    );
}
