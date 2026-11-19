//! 错误双轨：致命错误中止整次转换；单项失败记 warning 继续，
//! 结尾随 BuildReport 汇总（服务需要机器可读的报告）。
//!
//! core 的输入处理路径禁止 panic；壳层（服务）可另加 `catch_unwind`
//! 保险，但那不是 core 的契约。

use serde::{Deserialize, Serialize};

use crate::ir::SourceKey;

/// 致命轨：中止整次转换。
#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    /// 协作式取消触发（[`crate::progress::ProgressSink::is_cancelled`]）。
    #[error("cancelled")]
    Cancelled,
    /// 源不可读 / 无前端可识别。
    #[error("source error: {0}")]
    Source(String),
    /// 不可恢复错误。
    #[error("fatal [{code}]: {message}")]
    Fatal { code: &'static str, message: String },
}

/// 容忍轨：单项失败的结构化记录，最终进 BuildReport。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Warning {
    pub code: WarningCode,
    /// 定位到章/页/资产。
    pub source: Option<SourceKey>,
    pub message: String,
}

impl Warning {
    /// 便捷构造：带定位的告警。
    pub fn new(code: WarningCode, source: Option<SourceKey>, message: impl Into<String>) -> Self {
        Self {
            code,
            source,
            message: message.into(),
        }
    }
}

/// 告警类型码（机器可读；只增不改语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WarningCode {
    AssetFetchFailed,
    AssetTooLarge,
    AssetUnsupported,
    LinkUnresolved,
    PageExtractFailed,
    DirectiveUnresolved,
    StructureAmbiguous,
    EncodingLossy,
    DuplicateSource,
    /// 代码块语言/主题名无法解析（取决于 unknown_language_fallback 决定降级方式）。
    HighlightSkipped,
    /// 字体管线降级（2026-10-30 增）：下载/校验/子集/改名任一步失败——
    /// 能降级的回落 preset 子集或跳过内嵌并继续，不中止构建。
    FontFallback,
    /// pdf 前端乱码防线（2026-10-31 增）：控制字符/U+FFFD/私用区占比超阈值——
    /// 源多半缺 ToUnicode 或编码异常，照常出书但读者会见到乱码。
    PdfGarbledText,
    /// pdf 表格区域放弃语义重建（2026-10-31 增）：一期按区域截图降级。
    PdfTableSkipped,
    /// pdf 矢量插图降级为区域位图（2026-10-31 增）。
    PdfVectorRasterized,
    /// pdf 页眉/页脚/页码跨页重复模式剔除（2026-10-31 增）：汇总一条，含剔除行数。
    PdfNoiseStripped,
    /// pdf 内部 GoTo 链接未能解析为书内锚点，降级纯文本（2026-10-31 增）。
    PdfLinkDegraded,
    /// pdf 装饰区域剔除（2026-11-01 增）：浅底纹/同位水印不截图，文字照常提取。
    PdfDecorSkipped,
    /// epub 前端单章解析失败跳过（2026-11-19 增）：义务 5——坏章不中止，
    /// 汇总一条含跳过清单的 warning；全部章失败才落致命轨。
    EpubChapterSkipped,
    /// epub 前端资源缺失（2026-11-19 增）：manifest 声明或正文引用的资源
    /// 在 zip 容器中无字节（或被加密）——登记 Missing 降级继续。
    EpubAssetMissing,
    /// epub 前端 linear="no" spine 条目跳过（2026-11-19 增）：非正文流
    /// 语义，汇总一条含条目清单的 warning。
    EpubLinearSkipped,
}

impl WarningCode {
    /// kebab-case 名（与 serde 序列化一致），供人读日志使用。
    pub fn as_str(&self) -> &'static str {
        match self {
            WarningCode::AssetFetchFailed => "asset-fetch-failed",
            WarningCode::AssetTooLarge => "asset-too-large",
            WarningCode::AssetUnsupported => "asset-unsupported",
            WarningCode::LinkUnresolved => "link-unresolved",
            WarningCode::PageExtractFailed => "page-extract-failed",
            WarningCode::DirectiveUnresolved => "directive-unresolved",
            WarningCode::StructureAmbiguous => "structure-ambiguous",
            WarningCode::EncodingLossy => "encoding-lossy",
            WarningCode::DuplicateSource => "duplicate-source",
            WarningCode::HighlightSkipped => "highlight-skipped",
            WarningCode::FontFallback => "font-fallback",
            WarningCode::PdfGarbledText => "pdf-garbled-text",
            WarningCode::PdfTableSkipped => "pdf-table-skipped",
            WarningCode::PdfVectorRasterized => "pdf-vector-rasterized",
            WarningCode::PdfNoiseStripped => "pdf-noise-stripped",
            WarningCode::PdfLinkDegraded => "pdf-link-degraded",
            WarningCode::PdfDecorSkipped => "pdf-decor-skipped",
            WarningCode::EpubChapterSkipped => "epub-chapter-skipped",
            WarningCode::EpubAssetMissing => "epub-asset-missing",
            WarningCode::EpubLinearSkipped => "epub-linear-skipped",
        }
    }
}

impl std::fmt::Display for WarningCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表驱动钉子：每个变体的 kebab-case 名（新增变体漏配 as_str 或
    /// 改名即红；同时锁 Display 与 as_str 同源）。
    #[test]
    fn warning_code_as_str_is_exhaustive_kebab() {
        let table = [
            (WarningCode::AssetFetchFailed, "asset-fetch-failed"),
            (WarningCode::AssetTooLarge, "asset-too-large"),
            (WarningCode::AssetUnsupported, "asset-unsupported"),
            (WarningCode::LinkUnresolved, "link-unresolved"),
            (WarningCode::PageExtractFailed, "page-extract-failed"),
            (WarningCode::DirectiveUnresolved, "directive-unresolved"),
            (WarningCode::StructureAmbiguous, "structure-ambiguous"),
            (WarningCode::EncodingLossy, "encoding-lossy"),
            (WarningCode::DuplicateSource, "duplicate-source"),
            (WarningCode::HighlightSkipped, "highlight-skipped"),
            (WarningCode::FontFallback, "font-fallback"),
            (WarningCode::PdfGarbledText, "pdf-garbled-text"),
            (WarningCode::PdfTableSkipped, "pdf-table-skipped"),
            (WarningCode::PdfVectorRasterized, "pdf-vector-rasterized"),
            (WarningCode::PdfNoiseStripped, "pdf-noise-stripped"),
            (WarningCode::PdfLinkDegraded, "pdf-link-degraded"),
            (WarningCode::PdfDecorSkipped, "pdf-decor-skipped"),
            (WarningCode::EpubChapterSkipped, "epub-chapter-skipped"),
            (WarningCode::EpubAssetMissing, "epub-asset-missing"),
            (WarningCode::EpubLinearSkipped, "epub-linear-skipped"),
        ];
        for (code, name) in table {
            assert_eq!(code.as_str(), name);
            assert_eq!(code.to_string(), name, "Display 必须与 as_str 同源");
        }
    }
}
