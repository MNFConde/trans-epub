//! zip 容器安全层（10-contracts「epub 前端·输入安全」）：准入/兜底双层。
//!
//! EPUB 的 zip 容器是本项目首个由自有代码承接的不可信解析面（此前
//! 信任边界外包给 mutool / scraper）：
//!
//! - **准入层**（open，事前）：central directory 元数据校验——条目名过
//!   [`RelPath`] 校验（zip-slip 防穿越）、条目数上限、声明解压总量上限、
//!   条目名去重（防名字混淆）。违例即致命轨，不做容错降级。
//! - **兜底层**（read，事中）：流式解压逐条目累计限额，读后按实际字节
//!   复核——central directory 的声明本身不可信，声明与实际两级都查
//!   （谎报 sizes 的压缩炸弹在准入层过得了、在这里拦下）。
//!
//! 条目统一按 [`RelPath`] 编址（归一化后的 zip 内部路径），与章节
//! source/资产键同一编址空间（契约「epub 前端·编址」）。

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use trans_epub_contract::error::BuildError;
use trans_epub_contract::source::RelPath;

/// 条目数上限（准入层，central directory 声明值；先默认后实测定标）。
const MAX_ENTRIES: usize = 4096;
/// 解压总量上限（字节；准入层看声明、兜底层看实际，同一额度）。
const MAX_TOTAL_UNCOMPRESSED: u64 = 256 * 1024 * 1024;

/// 已通过准入校验的容器：条目按 [`RelPath`] 编址，读取走流式累计限额。
pub(crate) struct EpubContainer {
    archive: zip::ZipArchive<Cursor<Vec<u8>>>,
    /// 归一化条目名 → central directory 下标（目录条目不编址）。
    index: BTreeMap<RelPath, usize>,
    /// 兜底层已实际解压的累计字节。
    used: u64,
    /// 累计上限（测试注入小额度用；生产恒 [`MAX_TOTAL_UNCOMPRESSED`]）。
    limit: u64,
}

impl std::fmt::Debug for EpubContainer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // archive 内容不入 Debug（大字节面）；编址条目数与已用量即可定位
        f.debug_struct("EpubContainer")
            .field("entries", &self.index.len())
            .field("used", &self.used)
            .field("limit", &self.limit)
            .finish()
    }
}

impl EpubContainer {
    /// 生产入口：默认配额（契约数值 4096 条目 / 256 MiB）。
    pub(crate) fn open(bytes: Vec<u8>) -> Result<Self, BuildError> {
        Self::open_with_limits(bytes, MAX_ENTRIES, MAX_TOTAL_UNCOMPRESSED)
    }

    /// 条目是否存在（准入时已收录的名字）。
    pub(crate) fn contains(&self, path: &RelPath) -> bool {
        self.index.contains_key(path)
    }

    /// 已编址条目数（diag 维测用）。
    pub(crate) fn len(&self) -> usize {
        self.index.len()
    }

    /// 读取一个条目（兜底层：流式解压 + 累计限额，读后按实际复核）。
    pub(crate) fn read(&mut self, path: &RelPath) -> Result<Vec<u8>, BuildError> {
        let idx = *self
            .index
            .get(path)
            .ok_or_else(|| BuildError::Source(format!("epub 条目不存在: {}", path.as_str())))?;
        let mut file = self.archive.by_index(idx).map_err(|e| {
            BuildError::Source(format!("epub 条目打开失败: {}: {e}", path.as_str()))
        })?;
        if file.encrypted() {
            return Err(BuildError::Source(format!(
                "epub 条目被 zip 级加密: {}",
                path.as_str()
            )));
        }
        let declared = file.size();
        if self.used.saturating_add(declared) > self.limit {
            return Err(BuildError::Source(format!(
                "epub 解压累计超限：条目声明 {declared} 字节，已用 {}，上限 {}",
                self.used, self.limit
            )));
        }
        let mut out = Vec::with_capacity(declared.min(4 * 1024 * 1024) as usize);
        file.read_to_end(&mut out).map_err(|e| {
            BuildError::Source(format!("epub 条目解压失败: {}: {e}", path.as_str()))
        })?;
        self.used += out.len() as u64;
        if self.used > self.limit {
            return Err(BuildError::Source(format!(
                "epub 解压累计超限：实际 {} > 上限 {}（central directory 声明与实际不符）",
                self.used, self.limit
            )));
        }
        Ok(out)
    }

    /// 准入层：central directory 元数据校验（条目名 / 条目数 / 声明总量 /
    /// 去重）。任一违例 → 致命轨。
    fn open_with_limits(
        bytes: Vec<u8>,
        max_entries: usize,
        max_total: u64,
    ) -> Result<Self, BuildError> {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| BuildError::Source(format!("epub zip 容器解析失败: {e}")))?;
        if archive.len() > max_entries {
            return Err(BuildError::Source(format!(
                "epub 条目数超限：{} > {max_entries}",
                archive.len()
            )));
        }
        let mut index = BTreeMap::new();
        let mut declared_total = 0u64;
        for i in 0..archive.len() {
            let file = archive
                .by_index(i)
                .map_err(|e| BuildError::Source(format!("epub 条目元数据读取失败: {e}")))?;
            if file.is_dir() {
                continue; // 目录条目不编址、不可读
            }
            let name = file.name().to_string();
            let rel = RelPath::new(&name).map_err(|e| {
                BuildError::Source(format!("epub 条目名非法（防穿越拒绝）: {name:?}: {e}"))
            })?;
            if index.contains_key(&rel) {
                return Err(BuildError::Source(format!(
                    "epub 条目名重复: {}",
                    rel.as_str()
                )));
            }
            declared_total += file.size();
            if declared_total > max_total {
                return Err(BuildError::Source(format!(
                    "epub 声明解压总量超限：> {max_total} 字节"
                )));
            }
            index.insert(rel, i);
        }
        Ok(Self {
            archive,
            index,
            used: 0,
            limit: max_total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// 内存构造 zip（确定性：SimpleFileOptions 默认 deflate，内容即字节）。
    fn build_zip(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let buf = Cursor::new(Vec::new());
        let mut zw = zip::ZipWriter::new(buf);
        for (name, data) in entries {
            zw.start_file(*name, zip::write::SimpleFileOptions::default())
                .expect("start_file");
            zw.write_all(data).expect("write entry");
        }
        let buf = zw.finish().expect("finish zip");
        buf.into_inner()
    }

    fn rel(s: &str) -> RelPath {
        RelPath::new(s).unwrap()
    }

    #[test]
    fn open_and_read_roundtrip() {
        let bytes = build_zip(&[
            ("mimetype", b"application/epub+zip".to_vec()),
            ("OEBPS/content.opf", b"<package/>".to_vec()),
            ("Text/ch1.xhtml", b"<html/>".to_vec()),
        ]);
        let mut c = EpubContainer::open(bytes).expect("admission passes");
        assert!(c.contains(&rel("OEBPS/content.opf")));
        assert!(!c.contains(&rel("Text/missing.xhtml")));
        assert_eq!(
            c.read(&rel("Text/ch1.xhtml")).expect("read"),
            b"<html/>".to_vec()
        );
    }

    #[test]
    fn rejects_slip_entry_name() {
        // zip-slip：条目名带 .. 段，准入层直接拒绝
        let bytes = build_zip(&[("../evil.txt", b"x".to_vec())]);
        let err = EpubContainer::open(bytes).expect_err("slip rejected");
        assert!(err.to_string().contains("条目名非法"), "{err}");
    }

    #[test]
    fn rejects_absolute_entry_name() {
        let bytes = build_zip(&[("/abs.txt", b"x".to_vec())]);
        assert!(EpubContainer::open(bytes).is_err(), "绝对路径条目名拒绝");
    }

    // 注：重复条目名的毒例 zip 写侧无法构造（zip crate start_file 拒绝
    // 重名），由 scripts/gen-epub-fixtures.py 手拼字节生成 dup.epub，
    // 在 behavior 层钉准入去重（30-frontends.md「epub 前端」fixture 表）。

    #[test]
    fn rejects_entry_count_overflow() {
        let entries: Vec<(String, Vec<u8>)> = (0..4097)
            .map(|i| (format!("e{i}.txt"), vec![b'x']))
            .collect();
        let names: Vec<(&str, Vec<u8>)> = entries
            .iter()
            .map(|(n, d)| (n.as_str(), d.clone()))
            .collect();
        let bytes = build_zip(&names);
        let err = EpubContainer::open(bytes).expect_err("entry overflow rejected");
        assert!(err.to_string().contains("条目数超限"), "{err}");
        // 4096 条恰好不超限（边界）
        let entries: Vec<(String, Vec<u8>)> = (0..4096)
            .map(|i| (format!("e{i}.txt"), vec![b'x']))
            .collect();
        let names: Vec<(&str, Vec<u8>)> = entries
            .iter()
            .map(|(n, d)| (n.as_str(), d.clone()))
            .collect();
        assert!(
            EpubContainer::open(build_zip(&names)).is_ok(),
            "4096 条放行"
        );
    }

    #[test]
    fn rejects_declared_total_overflow() {
        // 小额度注入：声明总量超限在准入层拦下（额度 < 声明和才触发，
        // 等于额度放行——超限语义是严格大于）
        let bytes = build_zip(&[("a.txt", vec![b'x'; 1024]), ("b.txt", vec![b'y'; 1024])]);
        let err =
            EpubContainer::open_with_limits(bytes, 100, 2047).expect_err("declared total rejected");
        assert!(err.to_string().contains("声明解压总量超限"), "{err}");
    }

    #[test]
    fn rejects_actual_over_limit_when_declared_lies() {
        // 谎报 sizes：central directory 的 uncompressed size 改小（16），
        // 实际解压 1024 字节——准入层放行、兜底层按实际字节拦下
        let bytes = build_zip(&[("big.txt", vec![0u8; 1024])]);
        let patched = patch_declared_size(&bytes, "big.txt", 16);
        let mut c = EpubContainer::open_with_limits(patched, 100, 64)
            .expect("admission passes (declared 16 < 64)");
        let err = c
            .read(&rel("big.txt"))
            .expect_err("actual overflow rejected");
        assert!(err.to_string().contains("实际"), "{err}");
    }

    /// 把指定条目 central directory 的 uncompressed size 改成 `new_size`
    /// （模拟说谎的声明；压缩流原样，实际解压字节不变）。
    fn patch_declared_size(zip_bytes: &[u8], name: &str, new_size: u32) -> Vec<u8> {
        let mut out = zip_bytes.to_vec();
        let needle = b"PK\x01\x02"; // central directory file header 签名
        let mut found = 0usize;
        for i in 0..out.len().saturating_sub(46) {
            if &out[i..i + 4] == needle {
                // 偏移 28 起 46 字节定长头含 file name（长度在 28..30）
                let name_len = u16::from_le_bytes([out[i + 28], out[i + 29]]) as usize;
                let nm = String::from_utf8_lossy(&out[i + 46..i + 46 + name_len]);
                if nm == name {
                    // uncompressed size 在偏移 24..28
                    out[i + 24..i + 28].copy_from_slice(&new_size.to_le_bytes());
                    found += 1;
                }
            }
        }
        assert_eq!(found, 1, "exactly one central header patched");
        out
    }

    #[test]
    fn rejects_truncated_zip() {
        let bytes = build_zip(&[("a.txt", b"hello".to_vec())]);
        let cut = &bytes[..bytes.len() / 2];
        let err = EpubContainer::open(cut.to_vec()).expect_err("truncated rejected");
        assert!(err.to_string().contains("容器解析失败"), "{err}");
    }

    #[test]
    fn directory_entries_are_not_addressable() {
        let bytes = build_zip(&[("a.txt", b"x".to_vec())]);
        let mut c = EpubContainer::open(bytes).expect("open");
        assert!(!c.contains(&rel("dir")), "目录条目不编址");
        let err = c.read(&rel("nope.txt")).expect_err("missing entry");
        assert!(err.to_string().contains("不存在"), "{err}");
    }
}
