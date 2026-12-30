# Rust 与 Deox 双向调用

支持主机和[交叉编译目标](cross.md)的 C ABI。示例从仓库根目录运行，先用 `pixi run build` 构建编译器。

## Rust 调用 Deox

```sh
DEOX="$PWD/target/debug/deox" pixi run cargo run --manifest-path examples/ffi/Cargo.toml
```

[math.dx](../examples/ffi/math.dx) 导出更新函数并声明 Rust 求和函数。[build.rs](../examples/ffi/build.rs) 把静态库和绑定写到 Cargo 的 OUT_DIR，再通知 Cargo 链接。开发自己的多文件项目时，为所有参与构建的 dx 文件增加 rerun-if-changed。当 Cargo 的 TARGET 和 HOST 不同时，构建脚本会把 Rust 目标名传给 Deox。

交叉编译 Rust 主程序还需要对应的 Rust 标准库和链接器。以下命令假设已安装 cargo-zigbuild 和 aarch64-unknown-linux-gnu 的 Rust 标准库。

```sh
DEOX="$PWD/target/debug/deox" pixi run cargo zigbuild --manifest-path examples/ffi/Cargo.toml --target aarch64-unknown-linux-gnu
```

```deox
#[repr(C)]
struct Sample { tag: u8, value: i32, count: usize }

extern "C" fn rust_sum(data: &[u8]) -> i32;

export fn dx_update(sample: &mut Sample, data: &[u8]) {
    sample.value += rust_sum(data)
    sample.count = data.len()
}
```

在 [host.rs](../examples/ffi/host.rs) 中，`include!` 载入生成的 Rust 代码。每个导出函数生成一个外部声明，每个导入函数生成一个同名函数指针类型。用 `const _: dx::rust_sum = rust_sum;` 在 Rust 编译期检查函数签名。实际回调由链接器按名称解析，Rust 实现使用 `#[unsafe(no_mangle)]` 和 `extern "C"`。调用示例中的断言验证了字段偏移、切片长度和回调结果。

也可以单独生成文件。

```sh
pixi run target/debug/deox build examples/ffi/math.dx --emit=staticlib -O2 -o target/libdxmath.a
pixi run target/debug/deox build examples/ffi/math.dx --emit=rust -o target/bindings.rs
pixi run target/debug/deox build examples/ffi/math.dx --emit=obj -o target/math.o
```

库入口至少有一个 `export fn`，不能定义 main。导出名就是链接符号名，建议加项目前缀。私有辅助函数保留内部链接。库使用 LLVM 生成位置无关代码，支持 -O0、-O2、-Os 和 -Oz。obj 和 staticlib 的默认文件名分别为 deox.o 和 libdeox.a。rust 默认写标准输出。

## Deox 调用 Rust

```sh
rustc --edition=2024 --crate-type=staticlib examples/ffi/provider.rs -o target/libprovider.a
pixi run target/debug/deox build examples/ffi/client.dx --link target/libprovider.a -o target/client
target/client
echo $?  # 42
```

`--link` 可重复指定，按命令行顺序把文件传给主机 Clang 或目标 Zig CC。使用 `--cache-dir` 时仍可复用 Deox 目标文件，显式链接外部文件时每次重新链接。Rust 的依赖若需要其他系统库，也要提供相应链接输入。

## 表示与契约

| Deox | Rust 绑定 |
| --- | --- |
| i32、u8、usize、u64、bool | 对应同名 Rust 标量 |
| () 返回值 | ()，对应 C void |
| &T、&mut T | *const T、*mut T |
| &[T]、&mut [T] 参数 | 数据指针后紧跟 usize 元素数 |
| #[repr(C)] struct | 同字段顺序的 Rust #[repr(C)] struct，按引用传递 |

- 兼容 `extern fn` 简写。外部引用现在检查目标布局，原先直接引用普通结构体的代码需要为共享记录添加 `#[repr(C)]`。记录必须非空、非泛型、无析构，字段仅支持标量、非空定长数组、嵌套 C 布局记录。聚合体按值、切片返回值、泛型导出及直接传递 Vec、String、Box 均会被拒绝。需要共享缓冲区时传切片，由分配方释放。
- 指针必须对齐、非空并指向有效的已初始化数据。空切片也使用有效的对齐指针。长度以元素计，不能越过分配范围。可变借用期间保证独占，bool 只使用 0 或 1。被调用方不得把借用留到调用结束后。返回引用时，提供方还须保证底层对象覆盖调用方的全部使用期。
- Rust 调用外部函数需要 unsafe。调用双方负责保证签名匹配、生命周期和别名约束，禁止 panic 或异常跨 ABI 展开。用显式状态值表示可恢复错误。
