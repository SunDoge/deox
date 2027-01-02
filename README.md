# Deox

Deox 是一门面向原生应用的编译型语言。编译器用稳定版 Rust 实现，支持原生和交叉编译到 Linux、Windows、macOS 和 WebAssembly。标准库用 Deox 编写，内置在编译器中。项目目前处于预览阶段，采用 [Apache-2.0](LICENSE) 许可。参见[版本说明和已知限制](CHANGELOG.md)。

Deox 优先考虑日常开发的成本，包括写代码的便利性、冷构建和修改后的等待时间、编译缓存占用。常用抽象可以有可测量的运行时开销。所有权检查、确定性析构和[可选内存诊断](#可选内存诊断)帮助发现常见错误，语言不保证内存安全。修改编译器时可用[四核开发循环基准](benchmarks/wgpu-range/README.md)同时检查耗时和缓存增长。

## 从二进制包开始

发布工作流为 Linux x86-64 和 ARM64、macOS x86-64 和 ARM64、Windows x86-64 打包。Linux x86-64 包含 LLVM Debug worker，[其他四个包](scripts/dist/CROSS.md) 使用系统 Clang 生成目标文件，暂不支持该 worker 的函数级增量缓存。具体可用平台以各版本的发布附件为准。

准备好系统 Clang 和 C 开发环境。以下以 Linux x86-64 为例，在包含同一版本的二进制包及校验文件的目录中运行。

```sh
sha256sum -c deox-*-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf deox-*-x86_64-unknown-linux-gnu.tar.gz
cd deox
bin/deox --version
bin/deox check examples/hello.dx --borrow --strict
bin/deox test examples/hello.dx
bin/deox build examples/hello.dx -o hello
./hello
```

[示例](examples/hello.dx) 会输出 `Hello, Deox! 42`。移动安装目录时请一起保留 `bin/` 和 `libexec/`。详见[随包说明](scripts/dist/README.md)和[从源码构建](#开发与验收)。

从 [像素遍历示例](examples/modern.dx) 了解方法调用、枚举解构和容器遍历。另见[一等闭包示例](examples/closures.dx)、[UTF-8 和流式 I/O](spec/text-io.md) 及[表达式与控制流](spec/syntax.md)。

Deox 的值默认非空。用 [`core::Option<T>`](spec/syntax.md#非空与可选值) 表示可能缺失的业务值、引用或指针。编译器要求先处理缺失分支才能使用其中的值。

## 在 Plico 里开发界面

[桌面计数器](examples/plico/src/main.dx) 支持在启动时注入业务状态。控件和布局各自提供 `show`，例如 `plico::button(11, "+").primary().show(ui)`。自定义组件也可以像 `counter(10, "Local A", state.local_a).show(cells)` 一样组合。Linux 上指定本地 Plico 仓库后，可以打开原生窗口，或直接生成 PNG。

```sh
export PLICO_DIR=/path/to/plico
pixi run plico --state '{"local_a":42}'
pixi run plico-capture --state examples/plico/state.json -o target/plico/preview.png
```

预览默认关闭文件监听。在 [JSON 样例](examples/plico/state.json) 中只填要覆盖的字段，其他字段沿用 Deox 的初始值。更换 JSON 无需重新链接。用 `pixi run plico-build --preview` 生成可反复执行的预览程序，复制时请带上同目录的 `libdeox_plico_preview.so`。使用 `pixi run plico-build` 生成去掉注入功能的发布程序，无需预览动态库。详见 [Plico 状态注入、控件标识和测试](spec/plico.md)。

## 查看产物体积

```sh
deox build examples/json_stream.dx -o stream
deox size stream
deox size stream --by-function
deox size stream --by-module
deox size stream --by-generic
```

默认显示文件总字节数和各节在磁盘上的大小。后三种模式需要保留带长度的代码符号，建议在 strip 前使用。模块和泛型按 Deox 符号命名规则估算，方法和未知来源单列，内联代码归入调用方。符号可能重叠或缺失，不能用分组之和代替文件体积。

Linux x86-64 发布检查用解包后的编译器构建 `-O2` 动态链接示例。在系统 strip 后，hello 的上限为 32 KiB，json_stream 为 64 KiB。两者用来发现异常增长，不包含动态库及编译器本身。

## 格式化

`deox fmt` 内置了基于 dprint-core 的格式化器，无需安装 dprint。省略路径时从当前目录递归处理 `.dx` 文件，跳过隐藏目录、`target`、`vendor`、`node_modules` 和符号链接。

```sh
deox fmt src examples/hello.dx
deox fmt --check src
deox fmt --stdin < examples/hello.dx
```

`--check` 列出需要修改的文件并返回非零退出码，不会写文件。`--stdin` 只将结果写到标准输出，适合编辑器调用。默认使用四空格缩进、LF 换行，目标行宽为 100 列。格式化器会检查词法和括号配对，完整语法与类型检查请用 `deox check`。

## 单元测试

在源码文件顶层写 `#[test]`，测试函数可直接调用同文件的私有函数。

```deox
fn step(n:i32)->i32 { n+1 }

#[test]
fn increments() {
    assert(step(41)==42);
}
```

```sh
pixi run build
pixi run target/debug/deox test examples/unit_tests.dx
pixi run target/debug/deox test lib/collections.dx --list
pixi run target/debug/deox test lib/collections.dx --filter queue --sanitize all
pixi run target/debug/deox test lib/collections.dx --cache-dir target/test-cache --timings
```

- 测试是无参数、无泛型的同步函数，返回 `()`。测试文件可以没有 main。入口文件和通过 `app` 导入的本包模块参与测试，不运行外部包中的测试。
- `deox test` 编译一个原生可执行文件，每个测试在独立子进程中运行。断言失败打印源码位置，进程异常退出也记为失败，其他测试继续运行。有失败或没有匹配项时命令返回非零状态。
- `--list` 只列出测试。`--filter` 按 `路径::函数名` 子串筛选执行项，编译时仍检查整套测试。可用 `--link` 链接本地库。启用运行时检查时跳过缓存。测试程序使用 libc 的 atoi、puts 和 exit，请勿在测试构建中重复声明这些符号。
- 普通 build 和 check 排除测试函数。测试专用的导入与辅助函数可以放在 `comptime if build::test { ... }` 中。`--profile release` 切换编译期配置，测试仍以原生 -O0 运行。见[完整示例](examples/unit_tests.dx)。

## Zig CC 交叉编译

```sh
pixi run build
pixi run target/debug/deox targets
pixi run target/debug/deox build examples/owners.dx --target aarch64-linux-musl -O2 -o target/owners-arm64
pixi run cross-check
```

`--target` 支持 Zig 和 Rust 目标名。省略时原生程序沿用主机快速构建路径。支持的 12 个目标、缓存和模拟运行方式见[交叉编译指南](spec/cross.md)。

## WebAssembly

Linux 发行包默认通过 Zig 编译 WebAssembly。直接使用 LLVM/LLD 的 Wasm 后端和 WASI 运行库可[从源码构建并安装](spec/wasm.md#可选组件)，暂不单独发布。使用 Pixi 开发环境时会自动构建该后端。

```sh
pixi run target/debug/deox build examples/wasm/wasi.dx --target wasm32-wasi -Os -o target/wasi.wasm
pixi run target/debug/deox build examples/wasm/web.dx --emit wasm -Oz -o target/web.wasm
pixi run target/debug/deox build examples/wasm/web.dx --emit js -o target/web.mjs
pixi run target/debug/deox build examples/wasm/web.dx --emit ts -o target/web.d.mts
pixi run wasm-check
pixi run wasm-bench
```

WASI 程序使用 `main`。浏览器和 Node.js 模块使用 `#[export] fn`，通过 `extern "C" fn` 调用 JavaScript。见 [WebAssembly 指南](spec/wasm.md)。

## Rust 互操作

Rust SDK 可以用 `#[deox::export]` 导出函数、对象、方法、回调和异步接口。运行 `deox-bindgen libdesk.so -o desk` 从编译产物生成普通 Deox 包，在 Deox 中写 `desk::Counter::new(40)`、`counter.add(2)` 和 `stream.next().await`。详见[生成绑定与所有权约定](spec/bridge.md)。

```sh
pixi run bridge-check
PLICO_DIR=/path/to/plico pixi run plico-bridge-check
```

使用 `#[export] fn` 导出 Deox 函数，`extern "C" fn` 导入 Rust 函数。支持共享 C 布局结构体、切片、静态库和动态库。用 `deox build examples/ffi/point.dx --emit=cdylib --c-header point.h` 同时生成动态库和 C/C++ 头文件。原生构建也可加 `--rust-bindings point.rs` 生成 Rust 绑定。见 [双向调用指南](spec/ffi.md) 和 [Cargo 示例](examples/ffi)。

## C 与系统 API

[C 接口](spec/cffi.md) 支持 `extern "C" { ... }`、不透明句柄和 `c"…"` 字符串。指针和引用都非空，C 的可空地址用 `core::Option<*mut T>` 或 `core::Option<*const T>` 表示，布局仍是一个指针。可用 `-L` 和 `-l` 查找系统库。[文件示例](examples/cffi/file.dx) 用 Deox 的 `?` 和 `Drop` 管理 libc 文件句柄。

在 `deox.toml` 中声明 `clock = { header = "time.h" }`，就能在 Deox 中用 `import clock;` 和 `clock::clock_gettime(...)`。编译器按引用生成声明并缓存。也可用 `deox-bindgen --header` 预先生成普通 Deox 包。两种方式共用 [Clang 绑定生成器](spec/cffi.md)。运行 `pixi run cffi-check` 验证[系统时钟](examples/cffi/clock.dx)、[排序和查找回调](examples/cffi/sort.dx)、[SQLite 内存查询](examples/cffi/sqlite.dx)和 [Zstd 压缩解压](examples/cffi/zstd.dx)。

运行 `pixi run -e graphics graphics` 可将[山海之间](examples/graphics/src/main.dx)渲染为 `target/graphics/poster.png`，无需显示器。示例通过 [Deox 图形包](spec/graphics.md) 使用 Cairo 绘制路径、Pango 排版中英文。开发头文件、库与字体都在独立的 Pixi 环境中。

CLI 由 usage-rs 解析。运行 `target/debug/deox build --help` 查看输出格式和链接选项。

## 开发与验收

在 Linux x86-64 或 Apple Silicon macOS 上安装 Pixi、mise 和 Rust 稳定版工具链。Pixi 管理 LLVM 23.1、Clang 和 LLD，mise 管理 Zig 0.17.1。以下命令假设已在 shell 中激活 mise。未激活时，可用 `mise exec -- pixi run build` 等方式运行任务。

```sh
mise install zig
pixi install --locked
pixi run zig version
pixi run build
# Linux x86-64 完整验收
pixi run verify
```

verify 执行 Cargo 构建和测试，再用 opt 验证示例目录和 tests/run 中的成功样例的 LLVM IR，检查 MIR 输出和 pick 的退出码。也可以进入开发环境逐步执行。

```sh
pixi shell
llvm-config --version
cargo test --workspace
cargo build --workspace
target/debug/deox build examples/pick.dx -o target/pick
status=0
./target/pick || status=$?
test "$status" -eq 42
```

## 浏览代码

```sh
deox query examples/iter.dx
deox query examples/iter.dx --at 5:25 --std-dir lib
deox query examples/iter.dx --at 5:25 --complete --json
```

默认列出当前文件的声明。第二条命令跳到 `iter::filter` 的定义，打印路径、位置和签名。第三条按光标前的 `iter::fi` 补全公开成员。文本位置和 `--at` 使用从 1 开始的行号和 Unicode 字符列号。`--json` 输出数组，位置使用从零开始的 UTF-16 列号。`--stdin` 可以传入未保存的入口内容。

Zed 用户可以直接安装仓库里的 [Deox 开发扩展](editors/zed/README.md)，识别 `.dx` 文件并启动语言服务器。

其他编辑器给 `.dx` 文件配置语言服务器，启动命令为 `deox lsp`，通过标准输入输出通信。以下是通用配置示意，按编辑器的配置格式填写。

```json
{
  "command": "deox",
  "args": ["lsp"],
  "initializationOptions": { "stdDir": "/absolute/path/to/deox/lib" }
}
```

`stdDir` 可省略。内置标准库可查看签名，跳到标准库源码需要指定本地目录。服务器使用 Rust 的 `lsp-server` 和 `lsp-types`，提供文档大纲、悬停、跳转定义、基础补全、诊断和整篇格式化。两种入口共用编译器的名称解析和类型检查，能识别局部变量、普通函数、固有方法、字段和记录类型。补全限于本文件顶层声明和直接导入模块的公开成员。

只分析打开或更新的文件及其导入，不建立全仓索引。每次更新传完整文本，其他模块从磁盘读取。导航不下载 Git 包，也不运行 C 头文件翻译。加载失败时尽量保留当前文件大纲。语义查询可能在首个错误后缺失，检查构建是否通过请使用 `deox check`。

## 编辑器诊断

```sh
deox check src/main.dx --json --borrow
deox check src/main.dx --json --stdin < unsaved.dx
```

`--stdin` 只替换本次检查的入口内容，导入仍按入口路径从磁盘加载。使用 `--json` 时 stdout 输出一个包含 `success` 和 `diagnostics` 的 JSON 对象。每条诊断包含 `path`、`range`、`severity`、`code` 和 `message`。范围的 start 和 end 使用从零开始的行号和 UTF-16 列号，结束位置不包含在范围内。无对应源码的错误可能没有位置或错误码，此时相应字段为 null。遇到编译错误仍在首个错误停止。警告可有多条，`--strict` 使警告导致非零退出码，保留 warning 分类。

## 编译选项

```sh
target/debug/deox build examples/pick.dx -O2 --timings -o target/pick
target/debug/deox build examples/pick.dx --emit=mir
target/debug/deox build examples/pick.dx --emit=llvm-ir -o target/pick.ll
```

默认使用 -O0，原生程序默认写入 a.out。调试输出省略 -o 时写到标准输出。输出目录须已存在，成功后才替换文件。--timings 将解析、名称和类型检查、MIR 构建与验证、LLVM IR 生成以及机器码和链接各自耗时写到标准错误。

## 语言子集

```deox
fn pick(flag: bool, a: i32, b: i32) -> i32 {
    if flag { a } else { b }
}

fn main() -> i32 {
    let mut x = 40;
    x = x + 2;
    pick(x == 42, x, 1)
}
```

- UTF-8 文件，ASCII 标识符和 // 行注释。入口为唯一的 fn main() -> i32。
- 函数可前向调用和递归。参数和返回类型必写。let 从初值推断类型，let mut 允许重新赋值。
- i8、i16、i32、i64、isize、u8、u16、u32、u64、usize、f32、f64、bool，支持数值运算、显式转换、同类型相等 ==、带 else 的 if 表达式和带值的 return。
- 换行视为空白。`import`、`let`、赋值、`return` 和普通表达式语句以 `;` 结束。尾表达式保留块值。无返回值的独立控制流块和尾随闭包调用可省略分号。详见[语句与分号](spec/syntax.md#语句与分号)。

[deox-compiler](crates/deox-compiler) 包含前端、MIR 和 LLVM IR 生成，构建这个库无需编译原生 LLVM 工具。[deox](crates/deox) 提供 CLI、缓存、后端工具和链接。[deox-std](lib) 将同目录下的 Deox 标准库源码嵌入编译器，测试用例位于 [tests/](tests)。[deox-ffi](crates/deox-ffi) 是 Rust SDK 入口，[deox-macros](crates/deox-macros) 和 [deox-bindgen](crates/deox-bindgen) 共享 [deox-abi](crates/deox-abi) 的接口描述。运行 `cargo test --workspace --all-features` 覆盖核心 crate 和异步适配器。Plico 宿主依赖本地 checkout，保留[独立工作区](crates/deox-plico)。

## 结构体和资源

支持结构体、具名和位置构造、字段读取、按值方法、while、break、continue、单元结果和显式 Copy、Drop。移动和初始化检查在 build 中强制执行。详见[资源规则](spec/resources.md)。下面的示例在测试模式下打印析构顺序和分支标记，输出为逐行的 1、9、9、1、1、2、8，退出码为 42。

```sh
pixi run build
pixi run target/debug/deox build examples/resources.dx --test-trace --timings -o target/resources
target/resources
```

## 基准

运行 `pixi run gui-bench` 对比 Deox 和 Cargo 的空缓存构建、无改动、文案和逻辑编辑，包含[逐次启动应用的测量](spec/gui.md)。

Apple Silicon 上用 `pixi run build` 构建的开发版在默认 `-O0` 下使用 LLVM Debug Worker 生成 Mach-O 目标文件。运行 `pixi run target/debug/deox build examples/pick.dx --cache-dir target/objects --timings -o target/pick`，首次编译可见 `LLVM debug codegen`，重复执行可见 `executable cache hit`。通过 `--backend=llvm` 显式选择 Clang 或使用其他优化等级时，无缓存的单模块构建可以在一次 Clang 调用中完成代码生成和链接。详见[链接复用](spec/incremental.md#链接复用)。

运行 `pixi run bench`。使用 release 版 deox 编译 pick，分别记录 O0 和 O2 的首次进程启动和随后五次独立进程的端到端耗时及中位数。每次检查退出码，计时不包括 Cargo 构建、Pixi 启动或运行产物。没有清空操作系统文件缓存。[原始样本和机器信息](spec/baseline.txt)仅供同环境对照。

## 可选内存诊断

默认构建不承诺完整内存安全。开发时可用 `deox check FILE.dx --borrow --strict` 检查冲突借用，用 `deox build FILE.dx --sanitize=lifetime` 检查存储和容器视图失效，或用 `--sanitize=all` 同时启用 AddressSanitizer 与泄漏检查。见[模式、错误码与实测开销](spec/sanitizers.md)。

## 引用和切片

支持 &T、&mut T、数组、切片、索引和借用接收者。数组元素当前须可复制。见[二维裁剪](examples/image.dx)和[失效规则](spec/views.md)。

```sh
pixi run build
pixi run target/debug/deox check --strict examples/image.dx --timings
pixi run target/debug/deox build examples/image.dx -O2 -o target/image
target/image
```

check 分析函数内的引用来源，无需 Clang。它对聚合体字段和调用结果保守合并来源，可能误报或漏报。--strict 把 W0301 至 W0303 提升为失败。build 不运行这项分析，也不保证内存安全。

## Trait 和泛型

[嵌套约束示例](examples/hash.dx) 包含泛型结构体、显式实现和带约束函数。示例中的 Vec 和 Option 是用于验证类型求解的单字段结构体。支持普通方法、Trait::method 显式限定、透明别名、类型推断和显式类型实参。详见[泛型规则](spec/generics.md)。

```sh
pixi run target/debug/deox build examples/hash.dx -o target/hash --timings
target/hash
```

实现表及正负缓存按单次编译隔离。依赖源码在同一次编译中合并。泛型体检查、约束查询、缓存命中、实例化和 IR 字节数分别统计。

## 模块和标准库

外部包可以用项目相对路径或 Git 地址声明。`deox add ui --git "$REPO" --tag v1.0.0 --subdir packages/ui` 会稀疏检出指定包并写入 `deox.toml` 和 `deox.lock`，源码继续用 `import ui;`。`deox fetch --locked` 可预取依赖，之后用 `deox build --locked --offline src/main.dx` 离线构建。见 [Git 包和版本锁定](spec/packages.md)。

下游应用可以[通过 Git 锁定标准库](spec/packages.md#用-git-锁定标准库)，沿用 `import std::…;`。未指定来源时使用内置版本。

在 [lib/](lib) 编辑标准库后，运行 `pixi run std-check` 即可用已有编译器验证。使用 `--std-dir lib` 可直接编译工作区的库源码，新增模块也无需注册 Rust 代码。见[标准库开发流程](spec/modules.md)。

[GUI 基础 API](spec/gui.md) 包含浮点数学、格式化、分级日志、字符串解析和单调时间。[业务示例](examples/gui.dx) 把输入解析、进度插值、颜色和标签更新放在同一帧，复用字符串分配。用 `pixi run target/debug/deox build examples/println.dx -o target/hello` 构建[完整示例](examples/println.dx)，运行 `target/hello` 查看输出。

```deox
import std::io;

fn main() -> i32 {
    io::println("Count: {}  FPS: {:.2}", 42, 59.875f32);
    0
}
```

使用 `import std::core;` 后，通过 `core::unwrap_or` 等限定名触发模块加载。普通构建和检查跳过确定未使用的函数体，完整检查请运行 `deox check --all`。通过 `comptime if build::debug` 控制开发依赖，`#[persist]` 为开发状态生成快照方法。见[按需编译与状态恢复](spec/demand.md)和[示例](examples/restart.dx)。

模块、关联函数和枚举变体统一使用 `::`，字段和实例方法使用 `.`。例如 `mem::Vec::<i32>::new()` 和 `values.push(42)`。详见[路径和实例](spec/syntax.md)。

每个文件独立命名。`import app::pages::home as page;` 引入当前包的页面，`page::render()` 调用其公开函数。依赖包由 `deox.toml` 中的本地路径声明。`pub` 控制跨文件访问，`#[export]` 控制 ABI 导出，两者可写成 `#[export] pub fn`。见[模块与包](spec/modules.md)。

标准库的 core 提供 Option、Result 和 unwrap_or，stack 提供八个 i32 的定长栈，arena 提供八个链表节点的稳定存储。超出容量 trap。枚举负载支持复制、移动、ref 借用或 _ 忽略。可用 `core::map_err(value, [] |e| { ... })?` 显式转换错误。

[惰性迭代示例](examples/iter.dx) 用 `std::iter` 组合 filter、map 和 take。返回 `core::Option<T>` 的零参数闭包可直接用于 for 循环。泛型约束支持 [where 和 Trait 默认方法](spec/generics.md)。
[原生线程与同步](spec/thread.md) 提供闭包启动、自动等待、共享互斥锁和可关闭的 FIFO 通道。

[网络标准库](spec/net.md) 提供 TCP、UDP、IPv4/IPv6、主机名解析与 HTTP/1.1。可选的 [std::async_http](lib/async_http.dx) 通过 Tokio 和 AWS-LC 提供异步 HTTP/HTTPS、连接池和流式响应。见[回显服务](examples/net.dx)和 [Tokio 读写与取消](examples/tokio/app.dx)。Linux 已运行回环测试，macOS 和 Windows 已通过套接字交叉编译与链接检查。

只判断变体时，用 `value is core::Option::Some(_)` 或 `event is (Event::Idle | Event::Redraw)`。左侧只求值一次，默认借用，后续仍可用 `if let` 或 `match` 提取载荷。见[模式与循环](spec/syntax.md#模式与循环)。

[分词样例](examples/tokens.dx) 使用 Arena 保存两个数字节点，用跨节点引用重建数值，再调用 C 库 abs。支持的 C 签名和限制见[模块规范](spec/modules.md)。

```sh
pixi run target/debug/deox build examples/tokens.dx -O2 -o target/tokens
target/tokens
```

## 编译期求值

泛型负责类型抽象与约束。`comptime` 处理常见的宏任务，如编译期断言、分支裁剪和[按字段展开代码](spec/comptime.md#泛型和编译期展开)。`comptime fn` 允许函数在编译期执行，普通调用仍可传运行时参数。`comptime { ... }` 强制在编译期求值，`comptime if` 选择分支，`comptime for` 展开字段遍历。见[基础示例](examples/comptime.dx)。

[自定义字段属性](spec/comptime.md#自定义字段属性) 可由 Deox 库通过 `#has_attr` 和 `#attr` 在编译期读取。[示例](examples/field_attrs.dx) 展示同一字段如何同时指定数据库列名和界面标签。

普通函数在尖括号里声明类型和常量参数，圆括号只接收运行时参数。[混合特化示例](examples/specialize.dx) 演示数组长度推导、类型函数和字段反射。下面两次调用中 `DELTA` 都是 2，只生成一个 `adjust` 实例，运行时只传入 `x`。

```deox
fn adjust<T, comptime DELTA: i32>(x: i32) -> i32 {
    comptime if is_copy::<T>() { x + DELTA } else { x }
}

fn main() -> i32 {
    assert(adjust::<i32, comptime { 1 + 1 }>(0) == 2);
    adjust::<i32, 2>(40)
}
```

运行 `pixi run target/debug/deox check examples/specialize.dx --timings` 可查看实例数、编译期求值步数和缓存命中。详见[编译期规范](spec/comptime.md)。

## LLVM 和 TPDE

开发环境使用 conda-forge 的 `llvmdev` 和 `lld` 静态库。运行 `pixi run llvm-check` 检查当前 Linux x86-64 构建所需的归档及两个后端的动态依赖。用 `pixi run llvm-config --libdir` 查看目录。静态链接仅覆盖 LLVM 和 LLD，后端仍需系统运行库。普通开发构建会校验本地工具路径。

**打包**　安装 Anvix（本机验证版本 0.5.0），确保系统路径有 Clang 和 ld.lld。运行 `pixi run package` 会在 `target/dist/` 下生成 Linux x86-64 压缩包和 SHA-256 文件。[打包脚本](scripts/dist/package.py) 从 Cargo 构建报告收集原生 LLVM 后端，读取 Pixi 包缓存的第三方声明，再用 Anvix 归档。发布版按可执行文件位置寻找 `libexec/deox`。脚本会解包到临时目录，验证校验和、原生程序、函数缓存、Rust SDK 绑定生成与链接、通过 Zig 编译 WebAssembly 和 WASI。目标机仍需要[相应的系统工具](scripts/dist/README.md)。日常开发和 CI 的 `verify` 不依赖 Anvix。

**准备本地发布包**　从 Git 仓库运行 `pixi run --locked release-check`。脚本要求已跟踪的文件与 HEAD 一致，只用该提交生成源码包，在独立目录中解包、构建、跑工作区测试和标准库测试，再从这份源码打包并验证二进制。产物位于 `target/dist/v<版本>/`，进入该目录后运行 `sha256sum -c SHA256SUMS`。清单 `release.json` 记录提交、主机、工具版本和归档摘要。该命令不创建标签、不上传文件。

**版本管理**　[release-plz 配置](release-plz.toml) 使用 [Git 标签模式](https://release-plz.dev/docs/config#the-git_only-field)。所有 workspace 成员共用 `Cargo.toml` 中的版本和根目录的更新日志，发布时只为 Deox 创建一个 `v<版本>` 标签。各 crate 均保持 `publish = false`。详见[首发、自动发布和失败重试](scripts/dist/RELEASING.md)。

原生 `-O2` 可执行文件按调用关系分组，默认每 MiB LLVM IR 约一组，上限取可用 CPU 数和 12 中的较小值。`--codegen-units 1` 保留整模块优化，适合对比程序体积和运行时间。可以显式指定 1 到 24 组。指定 `--cache-dir` 时，编辑后按组复用目标文件。此选项不用于静态库、交叉编译和运行时诊断。

用 `pixi run --locked scale-bench --graphics --dense --rust` 对比同构的 Deox 和 Rust 图形命令程序。加 `--release` 测量优化构建，加 `--runtime` 对比生成程序。见 [wgpu 规模的合成程序实测](spec/scale.md)，含工作负载定义、冷编译、编辑后重建、运行开销和原始样本。

[四核 wgpu 区间跟踪基准](benchmarks/wgpu-range/README.md)在真实的 Rust wgpu 工程中修改纹理区间合并逻辑，并在两种规模的同构图形工程中比较该模块的 Rust 原版和 Deox 移植版。

主机构建默认 O0 在匹配的 Pixi 环境中优先使用静态链接 LLVM 23 的批量代码生成工具，O2 或工具缺失时使用 Clang。显式 `--backend=llvm` 可强制使用 Clang 生成目标文件。可选的 TPDE 需要 Git、CMake 3.25 以上、Ninja、Python 3、主机 C/C++ 编译器。首次构建从 GitHub 克隆固定版本及子模块，使用 Pixi 的 LLVM 开发库。在本机使用 GCC 14 和 LLVM 23.1.7 验证。

```sh
pixi run tpde
pixi run build
pixi run target/debug/deox build examples/pick.dx --backend=tpde -o target/pick
pixi run target/debug/deox build examples/image.dx --backend=auto -o target/image
pixi run compare
```

也可用 DEOX_TPDE_LLC 指定已构建的 tpde-llc。auto 先用 opt 校验 IR，只在 TPDE 不可用或不支持模块时回退并打印原因。tpde 严格模式直接失败。测试时有些聚合值返回指令不被 TPDE 支持。compare 验证退出码、析构日志及严格模式和自动模式的一致性，打印首次、重复样本及中位数。见[后端规则](spec/backend.md)。

## Debug 构建和增量缓存

原生 Debug 项目直接运行 `deox build src/main.dx` 或 `deox test src/main.dx` 就能复用上次构建。编译器找入口文件上层最近的 `deox.toml`。没有清单时，实际加载了其他本地模块的构建、单文件和多文件测试也会启用缓存，以入口目录为项目目录。只依赖标准库的独立单文件构建默认不缓存。

```sh
deox build src/main.dx --timings
deox build src/main.dx --no-cache
deox test src/main.dx --timings
deox clean
deox clean path/to/other-project
deox cache stats
deox cache gc --max-size 5GB
```

默认 LLVM 后端在 `-O0` 下按实际生成的函数数目选择粒度。最多 128 个定义时逐函数缓存，超过后分成最多 49 组。源码未变时可跳过前端和代码生成，Pixi 直接链接和受支持的 Linux 系统 Clang 还可复用已验证的输出。多模块可执行程序编辑普通函数体后，可复用其他模块的类型检查结果和 MIR。LLVM 只接收有变化的单元。见[四核前端缓存对照](benchmarks/wgpu-range/README.md#前端增量缓存)。`--emit obj` 和缺少批量 LLVM 后端的环境按整个目标文件缓存。Release、显式选择后端、交叉编译、运行时诊断和 IR 输出不自动缓存编译产物。

原生 Debug 项目先查本项目快照，未命中的 LLVM 单元可从用户级共享缓存复用。相同源码的新工作目录还可复用已有的多模块前端检查结果和 MIR。详见[跨项目复用与回收](spec/incremental.md#跨项目复用与回收)。

自动快照保存在 `$XDG_CACHE_HOME/deox/build` 或 `~/.cache/deox/build` 下，每个项目有独立的目录。`--timings` 显示目录、选用的粒度或缓存命中情况。`--no-cache` 跳过本次编译和 C 头文件缓存的读写。`deox clean [路径]` 只删除所选项目的自动快照，保留构建输出、Git 包、共享的 C 头文件缓存和手动指定的目录。只使用可信的本地缓存目录。

也可以手动选择缓存方式。

```sh
pixi run target/debug/deox build examples/pick.dx --cache-dir target/objects --timings -o target/pick
pixi run target/debug/deox build examples/gui.dx --cache-dir target/objects --function-cache --timings -o target/gui
pixi run target/debug/deox test lib/str.dx --cache-dir target/test-cache --function-cache --timings
pixi run incremental
```

`--cache-dir DIR` 沿用按内容保留历史版本的目标文件缓存。配合 `--function-cache` 可显式选择逐函数归档，超过 4096 个定义时分组。自动模式和显式函数缓存每个入口只保留最新一代代码快照，直接链接结果和 Rust 声明也分别覆盖更新。损坏的条目会重新生成。自定义工具配置变化时可设置 `DEOX_CACHE_EPOCH`。详见[缓存策略与计时](spec/incremental.md)和[缓存占用实测](spec/scale.md#增量缓存占用)。

Plico 预览自动启用函数缓存，Rust 宿主可用 `pixi run plico-build --preview --host-only` 单独准备。文案和业务逻辑编辑可复用宿主与入口对象。运行 `pixi run native-bench scalar` 或 `pixi run native-bench preview` 复测。[LLVM 与 Plico 编译速度对比](spec/native-build.md) 包含测试条件和发布版结果。

[后端比较](spec/backends.txt)和[增量基准](spec/incremental.txt)包含机器信息和原始样本。早期版本在本机 11 个小模块在 O0、O2 下共 22 组对照，缓存命中后重复构建耗时降幅的中位数为 43.00%。[M8 决策](spec/incremental.md)优先实施目标文件缓存。泛型代码共享、自举和跨平台 ABI 仍待后续评估。

在同一 Pixi 环境内编译、运行 deox 可直接启动链接器。构建时如发现 `$CARGO_HOME/bin/wild` 0.10.x，会优先使用它。设置 `DEOX_USE_BFD=1` 可切换到 Pixi GNU ld。设置 `DEOX_USE_CLANG_LINK=1` 可强制使用 Clang 驱动。[优化前后对比和复测方法](spec/speed.md)包含全量、重复、注释修改和依赖逻辑修改四组结果。

[最新编译速度对比与复测说明](spec/build-compare.md)覆盖常量泛型、运行时调用链、修改一个函数和直接调用 rustc 的对照。

## 无栈协程

[示例](examples/async.dx) 中，父任务循环等待两个子任务，暂停两次后返回 42。

```sh
pixi run cargo build --release
pixi run target/release/deox build examples/async.dx -O2 -o target/async
target/async
echo $?
```

- `async fn` 调用只在目标地址初始化任务。第一次 `poll(&mut task)` 开始执行，遇到 `yield_now()` 返回 false。就绪后可用 `result(&task)` 重复读取 Copy 结果。非 Copy 结果用 `result(&mut task)` 取走一次，取走后再次轮询或读取会触发 trap。
- `child().await` 在父帧内构造子任务。已有可变任务直接写 `task.await`，也可显式写 `(&mut task).await`。等待、取字段、调用方法和错误传播可连续写成 `request().await?.value()`。恢复时只重试待完成的轮询，参数表达式只执行一次。
- 帧包含状态、参数、局部槽和析构标记，不需要独立调用栈或堆分配。退出作用域会取消未完成的任务，按逆序清理仍持有的资源。见 [取消与恢复测试](crates/deox/tests/resources.rs)。
- 非泛型异步函数和固有方法可返回标量、`()` 或拥有数据且可移动的结构体和枚举。入口 main 保持同步。帧按值递归会报布局错误。借用的外部存储必须活到任务停止使用它，check 只提供有限的引用诊断。
- 原生 `select { value = read() => value, _ = timeout() => 0 }` 等待首个就绪任务，进入分支前取消其他任务。见[轮询与析构规则](spec/async.md#原生-select)。
- 原生目标可以导出异步函数并在 Rust 中直接 await。用 pixi run tokio-check 运行[双向 Tokio 示例](examples/tokio/app.dx)，验证定时器唤醒、嵌套等待和取消。详见[异步互操作](spec/async.md)。

## 地址稳定性

`#[immovable] struct Fixed { id: i32 }` 和协程帧不具备内置能力 Move。内嵌这类字段的值也不可移动，引用仍可移动。Copy 蕴含 Move。函数和结构体可声明 `T: Move`，只借用的泛型函数可接受 `&T`。未声明约束的泛型体在具体化后也会检查移动。

构造表达式和返回它的函数可直接初始化最终槽位，包括嵌套字段。已命名的不可移动值不能按值传参、返回、转移或覆盖。析构钩子接收原地址。此规则不保证引用的存活期，也没有引入 Forget 或完整借用检查。

## 尾随 lambda

在普通函数或固有方法上标记 `#[trailing]` 后，最后一个 `impl Fn` 或 `impl FnMut` 参数可以写在调用括号外。两种写法使用同一套闭包类型、捕获规则和静态分发机制。

```deox
#[trailing]
fn map<T, U>(value: T, transform: impl Fn(T) -> U) -> U {
    transform(value)
}

fn main() -> i32 {
    let offset = 2;
    let a = map(40, [offset] |x| { x + offset });
    let b = map(40) [offset] |x| { x + offset };
    assert(a == b);
    b
}
```

- 调用括号与捕获列表之间可以换行。无捕获时保留 `[]`，无参数时保留 `||`，没有其他实参时也保留 `()`，例如 `once() [] || { 42 }`。
- 独立的 `repeat(4) [&mut total] |i| { total += i; }` 可以省略末尾的分号。写成 `let b = map(40) [offset] |x| { x + offset };` 时，分号结束整个绑定。
- 调用可直接出现在条件中，例如 `if map(1) [] |x| { x == 1 } { 42 } else { 0 }`。
- 从旧语法迁移时，将回调类型 `fn(T) -> U` 改为 `impl Fn(T) -> U`，需要修改捕获状态时使用 `impl FnMut`。将 `{ x -> ... }` 改为带捕获列表的 `[] |x| { ... }`，并显式列出外部变量。
- 闭包可以按值传递和返回。闭包体是独立的同步函数，`return` 只退出闭包。协程挂起操作写在外层 async 函数里。内联由优化器决定。

[完整示例](examples/trailing.dx) 演示了循环调用、修改捕获变量和泛型推断。

## try 块与错误传播

`import std::core;` 提供 `core::Result<T,E>` 和 `core::Option<T>`。[示例](examples/try.dx) 中的 `checked` 返回 `Result<i32,i32>`。

```deox
let value = try {
    let x = checked(a)?;
    let y = checked(b)?;
    x + y
};
match value { core::Result::Ok(sum) => sum, core::Result::Err(code) => code }
```

- `?` 只求值一次。成功时取出负载，失败时清理当前作用域并将 Err 或 None 交给最近的 try 块。成功执行到块末尾时，自动将最后的表达式包装成 Ok 或 Some。return、break 和 continue 仍指向原来的函数或循环。
- 第一个 `?` 确定使用 Result 还是 Option。同一层的 Result 必须有相同的错误类型。无 `?` 时可从函数返回类型确定，或写成 `try::<Option<i32>> { 42 }`。
- 没有外层 try 块时，`?` 可从返回兼容类型的函数提前返回。闭包可在返回类型明确时使用 `?`，也可以使用自己的 try 块。协程可以在块内暂停和恢复。
- 允许转移可移动资源的所有权。暂不支持带自定义析构钩子的外层枚举、自动错误转换或自定义 Try 实现。

## 文件、路径和编码

- [std::ascii](lib/ascii.dx) 提供单字节判断与大小写转换。[std::encoding::hex](lib/encoding/hex.dx) 直接读写调用者提供的缓冲区，错误时保持输出不变。
- [std::encoding::json](spec/json.md) 支持动态文档和公开字段结构体的自动编解码。见 [JSON 示例](examples/json.dx)。
- [std::serde](spec/serde.md) 让 JSON 和 [std::encoding::form](lib/encoding/form.dx) 共用字段映射。[表单示例](examples/serde.dx) 把 HTTP 查询参数解码到结构体，再输出 JSON。
- [std::encoding::json_stream](spec/json.md#逐条读取) 从 io::Read 逐条解码数组和 NDJSON，支持单条字节上限与 [字段重命名](examples/json_stream.dx)。
- [std::path](lib/path.dx) 只按 `/` 做路径分解与拼接，保留 `..`，不访问磁盘，也不解析 Windows 盘符。
- [std::fs](lib/fs.dx) 提供同步文件读写、追加和带上限的读取。`File` 实现 `io::Read` 和 `io::Write`。写入时建议显式调用 `close()` 检查延迟错误。`fs::write` 会创建或截断文件。路径采用 C 运行库的窄字节表示，拒绝内部 NUL。见[下游项目测试](tests/fixtures/std_project.dx)。

## BLAKE3

`import std::blake3;` 提供纯 Deox 标量 BLAKE3，支持分段输入、带密钥哈希、密钥派生和可变长度输出。见[示例](examples/blake3.dx)和[接口、测试向量与开发循环基准](spec/blake3.md)。

## 分配器和容器

`import std::collections as c;` 提供 `c::HashMap<K,V>`、`c::HashSet<K>` 和 `c::VecDeque<T>`。三者都支持 `::new()` 和 `::new_in(allocator)`。参见[事件队列示例](examples/collections.dx)和[容器接口](spec/collections.md)。

```deox
import std::memory as mem;

fn main() -> i32 {
    let a = mem::limited_allocator(usize(128));
    let mut values = mem::vec_in::<i32>(a);
    values.push(40);
    let extra = mem::box_init_in(a) [] || { 2 };
    let mut label = mem::string_in(a);
    label.push_str("Deox");
    *values.get(usize(0)) + *extra.get()
}
```

Vec 和 String 会保留显式传入的分配策略，用于后续扩容。allocator() 使用系统分配器，limited_allocator(n) 设置单笔字节上限。也可使用默认分配器的 vec::<T>()、boxed(value)、string(bytes)。

[对象模型与 API](spec/memory.md) · [原地构造和显式分配器示例](examples/owners.dx) · [协程队列](tests/memory/task.dx)

`pixi run memory-check` 运行 AddressSanitizer 和泄漏检查。

### 并发文件搜索

[dxgrep](examples/dxgrep/README.md) 在 Linux 上用 Deox 实现目录遍历、线程池、正则和 JSON 行输出。原生入口可选用 `fn main(argc: i32, argv: *const *const u8) -> i32`，再调用 `env::args(argc, argv)` 获取参数。

`std::process::Command` 在 Linux 上通过参数数组执行程序，继承当前环境与标准流，执行失败返回 127。`std::error::Report<E>` 保留原始错误，允许逐层添加上下文。`time::unix_seconds()` 用于墙上时钟，耗时统计使用 Instant。

### 项目开发

```sh
deox init hello
cd hello
deox run
deox run src/main.dx -O2 -- --help
```

`init` 创建 deox.toml 和 src/main.dx，遇到已有文件会停止。`run` 使用现有构建缓存，在临时目录生成可执行文件，保留当前工作目录并传递程序退出码。`--` 后面的参数直接交给程序。

`deox check` 在不同函数之间继续类型检查，按源位置报告最多 32 个独立函数错误。解析失败仍会中止。终端颜色可用 NO_COLOR 关闭，`--json` 的诊断对象可含 help 字段。
