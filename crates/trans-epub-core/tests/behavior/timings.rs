//! per-pass 耗时字段（性能量化地基第一层，10-contracts「输出侧」）：
//! BuildReport.pass_timings 按执行序收集 pass 链耗时，与 diag 日志行
//! 同源同刻；序列化落 "pass-timings"（kebab-case）。

use std::sync::{Arc, Mutex};

use trans_epub_contract::config::ResolvedConfig;
use trans_epub_contract::progress::NoProgress;
use trans_epub_contract::source::Source;
use trans_epub_contract::testing::{MemVfs, MockFetcher};
use trans_epub_core::{Converter, Io};

use crate::support::FIXTURES;

const CHAIN: [&str; 5] = [
    "asset-resolve",
    "link-rewrite",
    "highlight",
    "code-wrap",
    "fonts",
];

fn convert(diag: Option<Arc<Mutex<Vec<String>>>>) -> trans_epub_contract::writer::BuildOutput {
    let vfs = MemVfs::from_dir(format!("{FIXTURES}/flat")).expect("fixture dir readable");
    let mut converter = Converter::new();
    if let Some(lines) = diag {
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
fn report_pass_timings_match_chain_order() {
    let output = convert(None);
    let got: Vec<&str> = output
        .report
        .pass_timings
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(got, CHAIN, "timings 按执行序覆盖全链");
    for t in &output.report.pass_timings {
        assert!(t.ms <= 60_000, "小书单 pass 耗时毫秒级: {t:?}");
    }
}

#[test]
fn pass_timings_collected_with_diag_too() {
    // diag 装配不影响 timings 收集（同源不同渠道，互不绑定的是呈现）
    let lines = Arc::new(Mutex::new(Vec::new()));
    let output = convert(Some(lines.clone()));
    let got: Vec<&str> = output
        .report
        .pass_timings
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(got, CHAIN);
    let diag_ms: Vec<u64> = lines
        .lock()
        .unwrap()
        .iter()
        .filter(|l| l.starts_with("pass "))
        .map(|l| {
            l.split(' ')
                .nth(2)
                .unwrap()
                .trim_end_matches("ms")
                .parse()
                .unwrap()
        })
        .collect();
    let field_ms: Vec<u64> = output.report.pass_timings.iter().map(|t| t.ms).collect();
    assert_eq!(diag_ms, field_ms, "diag 行与字段同源同刻");
}

#[test]
fn pass_timings_serialize_kebab_case() {
    let output = convert(None);
    let json = serde_json::to_string(&output.report).unwrap();
    assert!(
        json.contains("\"pass-timings\""),
        "kebab-case 字段名: {json}"
    );
    assert!(
        json.contains("\"name\"") && json.contains("\"ms\""),
        "PassTiming 字段: {json}"
    );
}
