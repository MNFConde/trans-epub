//! 报告呈现端到端（60-cli.md 职责 7 耗时行）：--report json 含
//! pass-timings 数组；text 模式 stderr 报告尾部含单行 timings。

use crate::support::{FIXTURES, run};

#[test]
fn report_json_contains_pass_timings() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("flat.epub");
    let result = run(&[
        &format!("{FIXTURES}/flat"),
        "-o",
        out.to_str().unwrap(),
        "--quiet",
        "--report",
        "json",
    ]);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    let report: serde_json::Value = serde_json::from_str(&result.stdout).expect("json report");
    let timings = report["pass-timings"]
        .as_array()
        .expect("pass-timings 数组");
    let names: Vec<&str> = timings
        .iter()
        .map(|t| t["name"].as_str().expect("name 字段"))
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
        "timings 按执行序覆盖全链: {timings:?}"
    );
    for t in timings {
        assert!(t["ms"].is_u64(), "ms 为数值: {t}");
    }
}

#[test]
fn text_report_appends_single_timings_line() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("flat.epub");
    let result = run(&[
        &format!("{FIXTURES}/flat"),
        "-o",
        out.to_str().unwrap(),
        "--report",
        "text",
    ]);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    let line = result
        .stderr
        .lines()
        .find(|l| l.starts_with("timings: "))
        .expect("报告尾部 timings 行");
    assert!(
        line.starts_with("timings: asset-resolve ") && line.contains("code-wrap "),
        "单行按执行序列 pass: {line}"
    );
    assert_eq!(
        result
            .stderr
            .lines()
            .filter(|l| l.starts_with("timings: "))
            .count(),
        1,
        "只一行 timings"
    );
}
