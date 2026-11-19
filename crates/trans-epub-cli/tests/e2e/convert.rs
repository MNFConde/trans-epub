//! 本地转换端到端：tree fixture → 真实 epub 产物。

use crate::support::{FIXTURES, run};

#[test]
fn converts_tree_fixture_to_epub() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("tree.epub");
    let result = run(&[
        &format!("{FIXTURES}/tree"),
        "-o",
        out.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(result.code, 0, "stderr: {}", result.stderr);
    let bytes = std::fs::read(&out).expect("epub written");
    assert!(bytes.len() > 4000, "epub too small: {}", bytes.len());
    assert_eq!(&bytes[..2], b"PK", "zip magic");
}

/// epub 前端（第五前端）端到端：golden 输入样书成功路 + DRM 致命轨。
/// DRM 走 BuildError::Source → 退出码 2（同 pdf 扫描版拒绝口径，10-contracts
/// 「epub 前端·失败双轨」）。
#[test]
fn converts_epub_fixture_and_epub_drm_is_usage_exit() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("epub.epub");
    let ok = run(&[
        &format!("{FIXTURES}/epub/golden"),
        "-o",
        out.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(ok.code, 0, "stderr: {}", ok.stderr);
    let bytes = std::fs::read(&out).expect("epub written");
    assert_eq!(&bytes[..2], b"PK", "zip magic");

    let dir2 = tempfile::tempdir().unwrap();
    let out2 = dir2.path().join("drm.epub");
    let drm = run(&[
        &format!("{FIXTURES}/epub/drm/drm"),
        "-o",
        out2.to_str().unwrap(),
        "--quiet",
    ]);
    assert_eq!(drm.code, 2, "stderr: {}", drm.stderr);
    assert!(drm.stderr.contains("DRM"), "stderr: {}", drm.stderr);
    assert!(!out2.exists(), "致命轨不落盘");
}
