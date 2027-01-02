# Deox 与 Rust、C 和 C++ 互操作

支持主机和[交叉编译目标](cross.md)的 C ABI。示例从仓库根目录运行，先用 `pixi run build` 构建编译器。

使用 Rust 属性宏和 `deox-bindgen` 自动生成 Deox 包，见 [Rust SDK 指南](bridge.md)。原生的异步导出和 Rust Future 适配器见[异步互操作](async.md)。

直接调用 C 系统接口、处理可空地址和 C 字符串，见 [C 与系统 API](cffi.md)。

## 生成 C 头文件和动态库

[point.dx](../examples/ffi/point.dx) 导出平移坐标和读取字节两个函数。以下命令在 macOS 上生成动态库和头文件，再编译运行 [C 示例](../examples/ffi/point.c)。

```sh
pixi run target/debug/deox build examples/ffi/point.dx --emit=cdylib --c-header target/point.h -O2 -o target/libpoint.dylib
clang -std=c11 examples/ffi/point.c -Itarget -Ltarget -lpoint -Wl,-rpath,"$PWD/target" -o target/point
target/point
```

Linux 上将库名换成 `libpoint.so`。省略 `-o` 时，macOS、Linux、Windows 分别输出 `libdeox.dylib`、`libdeox.so`、`deox.dll`。macOS 使用 `@rpath/<文件名>`。Windows 输出 DLL，可用动态加载方式调用。动态库依赖的外部函数可通过 `--link`、`-L` 和 `-l` 提供。

只需要声明时，使用 `--emit=c-header`，省略 `-o` 会写到标准输出。使用 `--emit=obj`、`--emit=staticlib` 或 `--emit=cdylib` 时，`--c-header` 可同时写出头文件。原生构建还可加 `--rust-bindings`。各输出文件需要不同路径。

```sh
pixi run target/debug/deox build examples/ffi/point.dx --emit=c-header -o target/point.h
pixi run target/debug/deox build examples/ffi/point.dx --target x86_64-linux-gnu --emit=cdylib --c-header target/point-linux.h -o target/libpoint.so
```

头文件只声明 `#[export]` 函数和它们引用的类型，支持 C++ 的 `extern "C"`。导出名需避开 C 和 C++ 关键字。`#[repr(C)]` 结构体通过指针传递，`&[u8]` 展开为 `const uint8_t *` 和 `size_t`，长度以元素为单位。调用方负责保证指针有效，遵守可变借用的独占要求。异步导出生成 `__deox_layout`、`__deox_init`、`__deox_poll` 和 `__deox_drop` 四个底层入口，见[异步互操作](async.md)。

## Rust 调用 Deox

```sh
DEOX="$PWD/target/debug/deox" pixi run cargo run --manifest-path examples/ffi/Cargo.toml
```

[math.dx](../examples/ffi/math.dx) 导出更新函数并声明 Rust 求和函数。[build.rs](../examples/ffi/build.rs) 通过 [deox.rs](../examples/ffi/deox.rs) 调用编译器。原生构建一次生成静态库和 Rust 绑定，写入 Cargo 的 `OUT_DIR`，再通知 Cargo 链接。开发自己的多文件项目时，为所有参与构建的 dx 文件增加 rerun-if-changed。当 Cargo 的 TARGET 和 HOST 不同时，构建脚本会把 Rust 目标名传给 Deox。

交叉编译 Rust 主程序还需要对应的 Rust 标准库和链接器。以下命令假设已安装 cargo-zigbuild 和 aarch64-unknown-linux-gnu 的 Rust 标准库。

```sh
DEOX="$PWD/target/debug/deox" pixi run cargo zigbuild --manifest-path examples/ffi/Cargo.toml --target aarch64-unknown-linux-gnu
```

```deox
#[repr(C)]
struct Sample { tag: u8, value: i32, count: usize }

extern "C" fn rust_sum(data: &[u8]) -> i32;

#[export] fn dx_update(sample: &mut Sample, data: &[u8]) {
    sample.value += rust_sum(data);
    sample.count = data.len();
}
```

[host.rs](../examples/ffi/host.rs) 将生成的声明放进私有的 `raw` 模块，再根据 [math.dx](../examples/ffi/math.dx) 的实际行为封装 Rust 方法。业务代码可以直接传切片。

```rust
let mut sample = dx::Sample { tag: 255, value: 30, count: 0 };
sample.update(&[5, 7]);
assert_eq!(sample.value, 42);
assert_eq!(dx::first(&[]), None);
```

这些方法由示例手写。封装前需确认 Deox 不保留借用地址，并满足索引和别名约束。每个导出函数生成一个外部声明，每个导入函数生成一个同名函数指针类型。用 `const _: dx::rust_sum = rust_sum;` 在 Rust 编译期检查函数签名。实际回调由链接器按名称解析，Rust 实现使用 `#[unsafe(no_mangle)]` 和 `extern "C"`。调用示例中的断言验证了字段偏移、切片长度和回调结果。

原生构建可以从同一次前端检查生成库和 Rust 绑定。两个文件必须使用不同的输出路径。绑定由同一份源码快照生成，缓存命中时校验源码和编译器身份。构建脚本可根据绑定内容决定是否需要重编 Rust 入口。`--rust-bindings` 适用于原生 `--emit=staticlib`、`--emit=obj` 和 `--emit=cdylib`。

```sh
pixi run target/debug/deox build examples/ffi/math.dx --emit=staticlib --rust-bindings target/bindings.rs --cache-dir target/math-cache --function-cache -o target/libdxmath.a
```

也可以单独生成文件。

```sh
pixi run target/debug/deox build examples/ffi/math.dx --emit=staticlib -O2 -o target/libdxmath.a
pixi run target/debug/deox build examples/ffi/math.dx --emit=rust -o target/bindings.rs
pixi run target/debug/deox build examples/ffi/math.dx --emit=obj -o target/math.o
```

库入口至少有一个 `#[export] fn`，不能定义 main。导出名就是链接符号名，建议加项目前缀。单模块中的私有辅助函数保留内部链接。函数级缓存使用带库前缀的隐藏符号实现跨单元调用。库使用 LLVM 生成位置无关代码，支持 -O0、-O2、-Os 和 -Oz。obj 和 staticlib 的默认文件名分别为 deox.o 和 libdeox.a。rust 默认写标准输出。

## Deox 调用 Rust

```sh
rustc --edition=2024 --crate-type=staticlib examples/ffi/provider.rs -o target/libprovider.a
pixi run target/debug/deox build examples/ffi/client.dx --link target/libprovider.a -o target/client
target/client
echo $?  # 42
```

`--link` 可重复指定，按命令行顺序把文件传给主机 Clang 或目标 Zig CC。使用 `--cache-dir` 时仍可复用 Deox 目标文件，显式链接外部文件时每次重新链接。Rust 的依赖若需要其他系统库，也要提供相应链接输入。

Linux 原生可执行文件链接外部 `.a` 时会启用 `--gc-sections`。即使一个归档成员包含多个函数，链接器也可以移除没有引用的独立段。只通过自定义段注册数据的库需要自行保留这些段。调试信息不会被主动剥离。生成静态库本身和 Zig 交叉链接不受此选项影响。

## 调用期间的闭包

原生 C 导入允许 `impl Fn` 和 `impl FnMut` 形参，回调接受标量和指针，可返回标量、指针或 `()`。只需要传递一个函数地址时，使用[无捕获的 C 函数指针](cffi.md#函数指针)。

```deox
extern "C" fn visit(values:&[i32], callback:impl FnMut(i32)->i32)->i32;

fn sum(values:&[i32])->i32 {
    let mut total=0;
    visit(values,[&mut total] |x:i32| {total+=x;x});
    total
}
```

每个回调在 C 参数列表中占两个连续的位置，先传环境指针，再传函数指针。上例对应 Rust 参数 `ctx: *mut core::ffi::c_void` 和 `callback: Option<unsafe extern "C" fn(*mut core::ffi::c_void, i32) -> i32>`。Deox 按闭包类型生成调用入口，栈上保存捕获值，返回时析构。多种闭包可以共用一个外部符号。

宿主只能在本次调用返回前、当前线程上使用回调和环境，禁止保存、跨线程传递或并发调用。可变回调还必须避免重入。宿主和回调都不能跨 C 边界展开异常。这一约定仅用于同步原生导入，Wasm 和导出函数不接受闭包参数。

## 表示与契约

| Deox | Rust 绑定 |
| --- | --- |
| i8、i16、i32、i64、isize、u8、u16、u32、u64、usize、f32、f64、bool | 对应同名 Rust 标量 |
| () 返回值 | ()，对应 C void |
| &T、&mut T | *const T、*mut T |
| `*const T`、`*mut T` | 同名 Rust 裸指针，要求非空。`()` 指向目标映射到 `core::ffi::c_void` |
| `core::Option<*const T>`、`core::Option<*mut T>` | 同一裸指针，零地址表示 `None` |
| `extern "C" fn(i32)->i32` | `unsafe extern "C" fn(i32)->i32`，可空时两端都包裹 `Option` |
| &[T]、&mut [T] 参数 | 数据指针后紧跟 usize 元素数 |
| #[repr(C)] struct | 同字段顺序的 Rust #[repr(C)] struct，按引用传递 |

- 兼容 `extern fn` 简写。外部引用检查目标布局。共享记录必须标注 `#[repr(C)]`，非空、非泛型、无析构。字段支持标量、指针、可空指针、非空定长数组、嵌套 C 布局记录。聚合体按值、切片返回值、泛型导出及直接传递 Vec、String、Box 均会被拒绝。需要共享缓冲区时传切片，由分配方释放。
- 引用必须对齐、非空并指向有效的已初始化数据。空切片也使用有效的对齐指针。长度以元素计，不能越过分配范围。可变借用期间保证独占，bool 只使用 0 或 1。被调用方不得把借用留到调用结束后。返回引用时，提供方还须保证底层对象覆盖调用方的全部使用期。
- Rust 调用外部函数需要 unsafe。调用双方负责保证签名匹配、生命周期和别名约束，禁止 panic 或异常跨 ABI 展开。用显式状态值表示可恢复错误。
- 如果多个模块都声明 `Handle` 或 `open`，Rust 绑定里重名的类型或导入签名依次得到 `_2`、`_3` 等后缀。各自的参数、字段和结果指向对应的类型。链接符号保持原名。

## Release 跨语言 ThinLTO 实验

在 Linux x86-64 的 Pixi 环境运行 `pixi run ffi-lto-check`。脚本使用同一份 `examples/ffi/host.rs` 和 `math.dx`，验证 Rust 调用 Deox 后回调 Rust。两种构建都运行相同断言，并用 `llvm-nm` 比较符号。当前工具链为 rustc 1.101.0（LLVM 23.1.8）、Clang 和 LLD 23.1.7。

1. 用 `deox build --emit=llvm-ir` 生成 IR，用 `--emit=rust` 生成 C ABI 声明。
2. 用 Clang 的 `-O2 -flto=thin -c` 生成含 ThinLTO 摘要的 bitcode。
3. 用 `rustc -O -Clinker-plugin-lto` 配合 Pixi LLD 链接两端，确保目标、布局和调用约定一致。

普通链接保留 `dx_first`、`dx_update`、`dx_zoom` 和 `rust_sum`。在本例中输入为常量，ThinLTO 消除了四个函数。实际应用的内联决策随输入和可见性变化。此实验没有修改默认 Cargo 示例的静态库构建。预先链接的 Wasm 或独立动态库无法参与这次原生跨语言优化。

[Plico 桌面宿主](plico.md) 使用同一份 Deox 源码开发和发布。开发时 Rust 持有窗口、控件树和快照字节。新 Wasm 模块通过 ABI 校验并成功声明界面后接管后续事件。发布时 Cargo 链接 Deox 原生静态库，通过生成的 Rust 绑定传递状态和短期借用的输出缓冲区。桌面示例尚未启用上面的 ThinLTO 实验。
