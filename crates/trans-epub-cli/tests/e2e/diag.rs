//! 维测日志端到端（60-cli.md 职责 8）：--diag / TRANS_EPUB_DIAG=1 时
//! 日志落 `<输出>.diag.log` 且含 per-pass 耗时行；未开启无文件。

use crate::support::{FIXTURES, run, run_with_env};

fn args(out: &std::path::Path) -> [String; 5] {
    [
        format!("{FIXTURES}/tree"),
        "-o".to_string(),
        out.to_str().unwrap().to_string(),
        "--quiet".to_string(),
        "--diag".to_string(),
    ]
}

#[test]
fn diag_flag_writes_log_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("tree.epub");
    let a = args(&out);
    let refs: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let result = run(&refs);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    let text = std::fs::read_to_string(out.with_extension("epub.diag.log"))
        .expect("diag log written next to output");
    assert!(
        text.contains("pass asset-resolve") && text.contains("pass fonts"),
        "含 pass 耗时行: {text}"
    );
}

#[test]
fn diag_env_enables_without_flag() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("tree.epub");
    let a = [
        format!("{FIXTURES}/tree"),
        "-o".to_string(),
        out.to_str().unwrap().to_string(),
        "--quiet".to_string(),
    ];
    let refs: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let result = run_with_env(&refs, &[("TRANS_EPUB_DIAG", "1")]);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    let text =
        std::fs::read_to_string(out.with_extension("epub.diag.log")).expect("env 开关同样落日志");
    assert!(text.contains("pass "), "含 pass 耗时行: {text}");
}

#[test]
fn no_diag_means_no_log_file() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("tree.epub");
    let a = [
        format!("{FIXTURES}/tree"),
        "-o".to_string(),
        out.to_str().unwrap().to_string(),
        "--quiet".to_string(),
    ];
    let refs: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
    let result = run(&refs);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    assert!(
        !out.with_extension("epub.diag.log").exists(),
        "未开启不得产生日志文件"
    );
}
