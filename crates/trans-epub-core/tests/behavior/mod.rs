//! 行为层：结构断言（zip 条目、nav/spine、链接改写、高亮、降级、
//! warning）——失败时可读的因果，随产品演进而调整。

pub mod asset_faults;
pub mod code_wrap;
pub mod commonmark_spec;
pub mod diag;
pub mod epub;
pub mod fonts;
pub mod highlight_faults;
pub mod md;
pub mod mdbook;
pub mod mdbook_faults;
pub mod pdf;
pub mod reporter;
pub mod scale;
pub mod timings;
pub mod web;
pub mod web_dirty;
