# 把 Rust API 提供给 Deox

只有 C 头文件时可用 [deox-bindgen --header](cffi.md#从-c-头文件生成绑定) 直接选取所需的声明。

Rust 侧选出业务需要的接口，加上 `#[deox::export]`。宏生成 C 入口和接口描述。`deox-bindgen` 从编译产物中读取描述，生成普通 Deox 包。使用方只需导入包、链接对应库。无需加载 Rust 共享库来生成代码，也无需把 Rust 的类型布局、虚表或分配器交给 Deox。

## 从示例开始

在仓库根目录运行 `pixi run bridge-check`。它在 Linux x86-64 上验证 [Rust SDK](../examples/bridge/sdk.rs)、[同步客户端](../examples/bridge/client.dx)、[异步客户端](../examples/bridge/async.dx) 和 [Tokio 宿主](../examples/bridge/host.rs)。要在本地保留生成结果，可以在 `pixi shell` 中运行以下命令。

```sh
cargo build -p deox -p deox-bindgen
cargo build --locked --lib --manifest-path examples/bridge/Cargo.toml --target-dir target/bridge-sdk
target/debug/deox-bindgen target/bridge-sdk/debug/libdesk.so -o target/demo/desk
target/debug/deox-bindgen target/bridge-sdk/debug/libdesk.a -o target/demo/desk --check
mkdir -p target/demo/app/src
printf '[dependencies]\ndesk = { path = "../desk" }\n' > target/demo/app/deox.toml
cp examples/bridge/client.dx target/demo/app/src/main.dx
target/debug/deox check target/demo/app/src/main.dx --all --strict --borrow
target/debug/deox build target/demo/app/src/main.dx --link target/bridge-sdk/debug/libdesk.so \
    --function-cache --cache-dir target/demo/cache -o target/demo/app-bin
target/demo/app-bin
echo $?  # 42
```

开发时只改 Deox 文件就只需重新运行最后的构建和程序。库路径是本机链接输入，发布时应另行安排动态库的查找路径，或链接匹配的静态库并提供它依赖的系统库。Linux 原生链接本地 `.so` 时，已验证的 Pixi Clang 使用主机 sysroot，以匹配由系统 Rust 工具链构建的动态库。

## 写一个 SDK

在应用自己的 Rust crate 中添加依赖，路径按实际目录调整。需要一种库格式时只保留对应的 `crate-type`。在 Rust 宿主中复用同一份 SDK 时需要 `rlib`。

```toml
[lib]
crate-type = ["cdylib", "staticlib", "rlib"]

[dependencies]
deox-ffi = { path = "../../crates/deox-ffi" }
```

```rust
use deox_ffi as deox;

#[deox::export]
pub struct Counter(i32);

#[deox::export]
impl Counter {
    pub fn new(start: i32) -> Self { Self(start) }
    pub fn add(&mut self, n: i32) { self.0 += n }
    pub fn value(&self) -> i32 { self.0 }
}
```

```deox
import desk;

fn main()->i32 {
    let mut counter = desk::Counter::new(40);
    counter.add(2);
    counter.value()
}
```

普通 Rust 函数和方法仍可由其他 Rust 代码直接调用。宏只导出标注的定义和标注的固有 `impl` 中的公开方法。可以把一组方法放在单独的 `impl` 中。对第三方类型，用本地结构体包装需要的部分。编译器的反向绑定见 [Rust 调用 Deox](ffi.md)。

## 类型与生命周期

| Rust API | Deox 视图与边界约定 |
| --- | --- |
| `bool`、`i8`、`u8`、`i16`、`u16`、`i32`、`u32`、`i64`、`u64`、`isize`、`usize`、`f32`、`f64` | 同名标量。普通函数也可以返回 `()`。 |
| `#[repr(C)]` 命名结构体 | Rust 实现 Copy，所有字段公开、无条件存在且为标量或同类记录。按值入参通过地址读取，返回结果写入调用方槽位。 |
| 无载荷枚举 | 变体按声明顺序编码为 u32，禁止显式判别值。构造与匹配都写 `InputError::Empty` 路径。 |
| `&T`、`&mut T`、`&[T]`、`&mut [T]` | 同步借用标量或 C 布局记录。切片展开成数据指针与元素数，空切片长度为零。 |
| `&str` | `&[u8]`，由 Rust 验证 UTF-8。 |
| `String`、`Vec<T>` | 同步输入接收切片，异步输入接收拥有存储的 Deox 对象。调用开始时 Rust 复制输入。返回值复制到 Deox 管理的缓冲区，Rust 释放原分配。元素必须为标量或 C 布局记录。 |
| 普通结构体及其 `&self`、`&mut self` 方法 | Rust 保留对象，Deox 包装私有 u64 句柄并自动 Drop。通过引用传参，构造函数可返回拥有对象的句柄。 |
| `Arc<Counter>` | `SharedCounter` 支持显式 `.clone()` 和同步只读方法。异步函数可接收独立持有的共享句柄。 |
| `Box<dyn Operation>` | 导出对象安全的同步 trait，方法通过 Rust 端动态分发。虚表留在 Rust。 |
| `Option<T>`、`Result<T,E>` 返回值 | 映射为 `std::core` 中的枚举。只读取活动分支的输出槽位，支持一层包装。 |
| `&dyn Fn(...)`、`&mut dyn FnMut(...)` | [同步回调](ffi.md)。显式捕获，参数为标量，返回标量或单元。 |
| `async fn`、`impl Stream<Item=T>` | 由宿主驱动的本地任务和可用 `.next().await` 读取的流。 |

请使用简单类型名和具体签名。泛型、跨边界引用返回、裸指针、携带数据的自定义枚举和任意嵌套的容器需要先在 SDK 中适配。句柄只属于创建它的线程和 SDK 实例。Rust 端检查对象类型、过期句柄和不兼容的对象借用。外部调用方仍需保证指针有效、内存已初始化、借用互不冲突并且库存活到最后一个对象释放。运行时检查不能验证任意外部指针。

## Tokio 与流

启用 `deox-ffi` 的 `async` 功能，Rust 宿主与 SDK 共同链接一份 [deox-async](../crates/deox-async) 和一份请求表。示例用 `rlib` 接入宿主，把 Deox 编译为静态库。独立动态库若各自带有运行时，请求表会分离。导出的 Rust 异步函数接收拥有数据的参数，允许不透明对象的异步方法。同步工厂可返回实现 `futures_core::Stream` 的对象。

```deox
let core::Result::Ok(text) = desk::lookup(mem::string("hello")).await else { return 1; };
let mut stream = desk::sequence();
while true {
    let core::Option::Some(n) = stream.next().await else { break; };
    sum += n;
}
```

等待时通过 `std::task` 借用当前执行器的唤醒器。就绪后使用一次性令牌取出 Rust 结果。取消帧会释放待处理的请求。每条流同一时间只允许一次读取，取消读取会解除独占借用。读到结束后再次读取仍然返回 None。执行器和导出的 Deox 任务约定见[异步互操作](async.md)。

## 版本与构建

- 默认命名空间来自 Cargo crate 名。用 `#[deox::export(namespace = "desk")]` 显式指定时，需要在相关定义与 impl 上保持一致。含多个命名空间的库使用 `--namespace desk` 选择。
- SDK 在目标文件的 `.deox` 节中保存版本、名称、字段和签名。生成器检查实际符号，输出 `deox.toml`、`src/lib.dx`、`abi.json`。内容相同的文件保持时间戳，未标记为生成文件的内容不会被覆盖。CI 用 `--check` 检查过期绑定，不写文件。
- ABI v1 的符号包含签名摘要。调用还依赖其所引用类型的布局校验符号，包括嵌套字段。接口或字段变化后应重新生成并重新链接。每个目标使用对应的 SDK。当前端到端测试覆盖 Linux x86-64。
- 普通适配函数的状态码 0 表示成功，1 表示 Err 或 None，2 表示输入或句柄无效，3 表示捕获了 Rust panic。生成的 Deox 包装只把业务分支交给调用者，遇到协议错误会触发断言。进程采用 panic=abort 时无法捕获 panic。
- [检查脚本](../scripts/bridge-check.sh) 还会比较普通链接和 ThinLTO 的符号。后者使用 Clang 的 `-flto=thin`、Rust 的 `-Clinker-plugin-lto` 和兼容版本的 LLD。简单示例的 Deox 入口、Rust 调用和枚举校验都能被消除。不同程序的内联结果取决于优化器。

## Plico

运行 `PLICO_DIR=/path/to/plico pixi run plico-bridge-check`，需要系统 Fontconfig 开发包和 pkg-config。[应用侧适配层](../examples/bridge/plico/sdk.rs) 直接依赖 `plico-tree`，只暴露 Page 与 Button。[客户端](../examples/bridge/plico/client.dx) 用调用点生成键，在无窗口测试中改变按钮文字，通过 Plico 的语义动作触发两次点击。静态库和动态库两种构建都校验控件 ID、点击回调和 Deox 中的计数。现有[桌面宿主](plico.md)仍可独立使用。

## 迭代耗时

先运行 `pixi run plico-bridge-check` 取齐 Cargo 依赖，再运行 `pixi run plico-bridge-bench`。需要 rustup 和当前 Rust 工具链。以下是 Linux x86-64、Intel Core Ultra 9 285K、Rust 1.101.0 和 Pixi LLVM 23.1.7 下的无窗口按钮示例，使用 Release 版 Deox 编译器构建 Debug 程序。空缓存指全新的 Deox 编译缓存目录，系统文件缓存仍可能命中。

| 预先构建的 Plico SDK | 空缓存 | 修改 main 中一个表达式 | 源码不变 |
| --- | ---: | ---: | ---: |
| 动态库 | 38.23 ms | 39.70 ms | 32.15 ms |
| 静态库，开启段裁剪前 | 1826.15 ms | 1825.85 ms | 1825.43 ms |
| 静态库，开启段裁剪后 | 1125.23 ms | 1124.79 ms | 1110.92 ms |

计时从启动一次 `deox build` 到链接结束。预热一轮后取七轮中位数，每次构建后单独执行产物并检查返回值。每轮先从新缓存构建，再改一处返回值，最后原样重建。修改时复用 14 个编译单元，重编 1 个。显式 `--link` 在源码未变化时也重新链接。两次静态库测试都保留调试信息，使用同一链接器。这个小程序主要衡量链接固定成本，不能外推为完整 GUI 项目的耗时。

在最后一轮测试中，独立的空 Cargo 目录同时构建 Rust SDK 的两种库耗时 14.45 秒，从动态库生成 Deox 包耗时 3.96 毫秒。两项各测一次，未计入上表。依赖已下载，禁用 Rust 编译包装器，使用示例的 dev 配置。只改 Deox 业务逻辑时可复用这两步的产物。
