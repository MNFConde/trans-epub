---
type: docs
status: active
summary: "安装指南：GitHub Releases 预编译二进制（win/linux/mac × x64/arm64）、cargo install --git、源码构建（Rust 1.85+）三种方式"
tags: [trans-epub, guide, install]
created: 2026-10-25
updated: 2026-11-20
related: ["README.md", "cli.md"]
authoring_mode: ai_generated
---

# 安装

三种方式任选；命令用法见[命令参考](cli.md)。

## 预编译二进制（推荐）

从 GitHub 仓库的 [Releases](https://github.com/) 页下载对应平台的压缩包，解压即得单个可执行文件 `trans-epub`，无运行时依赖。

| 平台 | 目标 |
|---|---|
| Windows | x64、arm64 |
| Linux | x64、arm64（静态链接，无 glibc 版本要求） |
| macOS | x64、arm64 |

## cargo 从源码安装

```bash
cargo install --git https://github.com/MNFConde/trans-epub trans-epub-cli
```

本地需要 Rust 工具链。

## 从仓库构建

```bash
git clone https://github.com/MNFConde/trans-epub
cd trans-epub
cargo build --release
# 产物：target/release/trans-epub
```

需要 Rust 1.85+（MSRV 由仓库根 `Cargo.toml` 的 `rust-version` 声明，cargo 会拒绝过旧工具链）。pdf 前端的 MuPDF C 源在构建期编译，另需 C/C++ 编译器与 libclang（bindgen）：Linux `apt install build-essential libclang-dev`；Windows 需 VS Build Tools（C++ 工作负载）+ LLVM（`scoop install llvm`）；macOS Xcode CLT 自带。预编译二进制无此要求。 EPUB 输入侧无额外系统依赖（zip + quick-xml 纯 Rust，musl 同源）。
