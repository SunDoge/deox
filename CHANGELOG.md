# Changelog

## [Unreleased]

## [0.2.0](https://github.com/SunDoge/deox/compare/v0.1.1...v0.2.0) - 2027-01-02

### Added

- *(ffi)* generate C headers and export shared libraries
- *(macos)* enable native LLVM debug builds and incremental linking on Apple Silicon
- *(cli)* initialize projects and run native programs with forwarded arguments
- *(check)* collect independent function diagnostics and share help with editors
- *(std)* add native arguments, directory traversal and concurrent dxgrep
- *(std)* spawn native threads with owned closures and shared synchronization
- *(lsp)* use lsp-server and lsp-types and add a Zed extension
- *(tooling)* share lightweight source navigation between deox query and stdio LSP
- *(check)* report structured diagnostics and check unsaved entry buffers
- *(cli)* inspect native artifact sizes by section and symbol group
- *(lang)* support default methods, where bounds and lazy iteration with owned items
- *(comptime)* [**breaking**] expose user-defined field attributes to Deox libraries
- *(serde)* support field renaming and streaming JSON records
- *(std)* [**breaking**] add typed JSON codecs with specialized field reflection
- *(async)* transfer owned blocking jobs to a Tokio host
- *(types)* check associated types and static impl returns for iterators
- *(std)* share serde mappings across JSON and URL-encoded forms
- *(http)* configure idle connection reuse and connect deadlines
- *(std)* add short-circuit queries and allocator-aware iterator collection

### Other

- *(compiler)* overlap MIR replay and parallelize large LLVM partitions
- *(compiler)* streamline source lookup and drop elaboration and parallelize MIR group hashes
- *(debug)* skip unchanged IR groups and reuse verified system link outputs
- *(comptime)* [**breaking**] decouple uniqueness from field attributes
- *(release)* build portable Deox packages in parallel with cargo-zigbuild

## [0.1.1](https://github.com/SunDoge/deox/compare/v0.1.0...v0.1.1) - 2026-12-31

### Added

- *(std)* support Git-pinned modules and add file, path, ASCII and hex APIs

### Fixed

- *(llvm)* link the debug worker with pinned LLD on release runners

## 0.1.0

首个预览版本。发布目标为 Linux x86-64 上运行的编译器。语言、标准库、缓存格式和工具接口仍可能调整。

### 语言和标准库

- 模块和类型成员使用 `::`，实例成员使用 `.`。泛型实参显式写成 `::<T>`。支持独立的 `comptime` 参数、编译期条件和按需特化。
- 支持带捕获列表的闭包、显式启用的尾随闭包、`try`、`?`、无栈协程和后缀 `.await`。
- `is` 以共享借用检查枚举变体，支持 `event is (Event::Idle | Event::Redraw)` 这样的多模式判断。
- 默认非空，使用 `Option` 和 `Result` 处理缺失值和失败。提供移动、析构、原地构造、不可移动类型和可选运行时检查。
- 标准库由 Deox 编写，随编译器内置。提供显式分配器、Box、Vec、String、HashMap、HashSet、VecDeque、UTF-8、流式 I/O、数学、计时、编译期格式化和日志。

### 工具链

- 提供 `deox check`、`build`、`test`、`targets`，支持本地包、稀疏 Git 依赖、锁文件和离线构建。
- 原生 Debug 项目与测试默认开启增量缓存，自动选择逐函数或分组快照。`--no-cache` 跳过本次缓存，`deox clean` 清理当前项目的自动快照。
- 支持原生 LLVM 后端、原生 `-O2` 可执行文件的并行代码生成和分组缓存、WebAssembly、WASI 和通过 Zig 进行交叉编译。
- 支持从 C 头文件按需导入声明，使用 `deox-bindgen` 从 C 和 Rust SDK 生成绑定。源码包附带 Tokio、Plico、Cairo 和 Pango 集成示例，这些外部库需要另行准备。

### 使用限制

- 编译器的借用诊断覆盖部分常见错误。裸指针、FFI、失效引用和外部资源生命周期仍需开发者检查。
- 单个程序最多包含 16,384 个函数实例，普通函数也计入。自动缓存超过 128 个定义时改用分组，显式 `--function-cache` 的分界为 4,096 个。编辑源码后仍需运行前端。
- 二进制包附带原生 LLVM 后端。Wasm 编译可使用 Zig 或自行构建同版本的 Wasm 组件。原生链接需要系统 Clang 和 C 开发环境，其他跨平台目标可能需要 Zig。详见随包说明。
