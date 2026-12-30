# 按需编译与开发状态快照

## 配置和检查

`build.debug` 和 `build.release` 是互斥的编译期布尔值。默认 `check` 和 `build -O0` 使用 debug，`-O2`、`-Os`、`-Oz` 使用 release。可通过 `--profile debug` 或 `--profile release` 独立选择配置。生成绑定和二进制时请使用同一配置。

```deox
if comptime build.debug {
    mod inspector;
}

fn main() -> i32 {
    if comptime build.debug { inspect() }
    42
}
```

顶层和函数体均可使用上面的条件，也接受 `comptime if build.debug`。预选只识别直接的配置条件。未选中的代码仍需能分词、花括号配对，不读取其中的模块，也不解析或检查相应函数体。普通的 `comptime if` 仍遵循原有泛型规则。配置参与缓存键。

```sh
pixi run target/debug/deox check examples/restart.dx --all
pixi run target/debug/deox check examples/restart.dx --all --profile release
pixi run target/debug/deox build examples/restart.dx -O2 --profile debug --timings -o target/restart
```

普通 `build` 和 `check` 先登记签名。编译器从 main、export、析构等入口按名字追踪调用，跳过确定不需要的函数体。对同名方法保守地检查所有候选。特化时按解析后的具体调用收集实例。生成 LLVM IR 前再次追踪 MIR、记录字段、析构、协程、字符串和内存运行库。用 `--timings` 查看 `deferred bodies` 和 `MIR functions skipped`。

普通检查可能漏掉未使用函数里的错误和引用警告。CI 可分别对两种配置运行 `check --all --strict`。它会检查当前配置下全部导入和函数体，泛型仍只特化实际发生的调用。Rust API 的 `Sources::load` 保留默认的完整检查行为，`Sources::configured(path, src, debug, all)` 可指定策略。

## 显式引入模块

```deox
mod core;
use core::{Option, unwrap_or};

dep theme;
use theme::accent;

fn main() -> i32 {
    unwrap_or(Option::Some(42), 0)
}
```

- `mod` 声明同包模块，`dep` 声明外部包。保留裸声明会直接加载，适合提供隐式实现的模块。
- 同文件的 `use` 清单列出可以触发加载的名字。上例普通构建跳过 theme，`check --all` 仍会读取它。引用判断按当前配置下的标识符保守匹配，局部同名变量或未调用函数中的名字也可能触发加载。
- 加载时检查清单中的声明。重复导入同名符号、缺少配套的 mod 或 dep、找不到指定声明会报告 E0506。导入环仍报 E0505。
- 当前所有已加载文件共享声明空间。`use` 仅控制加载时机，不提供 Rust 的可见性、改名或独立命名空间。每个使用模块的文件应显式声明自己的依赖。互相依赖的页面可把共享状态提取到第三个模块。

## 开发状态快照

```deox
mod memory;

#[persist]
struct State {
    #[rename("count")] total: i32,
    query: String,
    #[transient] texture: u64,
}
```

debug 配置下编译器为非泛型结构体生成 `save(&self) -> Vec<u8>` 和 `restore(&mut self, data: &[u8]) -> bool`。宿主负责在重启前保存字节，在新程序里创建默认状态，再调用 restore。示例见 [restart.dx](../examples/restart.dx)。[集成测试](../tests/demand.rs) 在两个不同的原生程序之间传递快照，覆盖字段变化和无效数据。没有自动写盘或重启窗口。

支持 i32、u8、usize、u64、bool 和 String。临时字段可标注 `#[transient]`。字段名变更后用 `#[rename("旧名")]` 固定旧键。新字段、类型改变的字段和临时字段保留当前值。删除字段及顺序变更不影响其他字段。restore 在修改状态前验证长度、标量范围和 UTF-8，失败返回 false。字符串按 UTF-8 重建，分配器、指针和内存布局不进入快照。

格式头为字节 `44 58 01`（十六进制）。每项包含一字节键长、`结构名.字段名:类型`、四字节小端负载长度和负载。整数用小端序，usize 以 8 字节保存，bool 用 0 或 1。适用于本地开发状态，宿主应限制输入大小。release 配置不生成方法，也不通过派生引入 persist 模块，调用处应放在调试条件中。

## 函数缓存和基准

```sh
pixi run target/debug/deox build examples/restart.dx --cache-dir target/objects --function-cache --timings -o target/restart
pixi run demand-bench
```

默认按组缓存。可选的 `--function-cache` 用于 Pixi 原生 Debug 后端，每个对象的键包含函数 IR、引用的声明和共享布局等信息。修改源码后仍要重新运行前端，共享声明与常量变化可能影响多个对象。超过 4096 个函数或重复的模块头超过 64 MiB 时回退分组。此选项增加文件读写和链接输入，建议先在实际工程上测量。

Intel Core Ultra 9 285K，Linux x86-64，Release 编译器。主文件返回 42，另一个模块包含 2000 个未调用的五行函数。先预热一次，然后独立启动 9 次取中位数，关闭 Deox 缓存。数字均为毫秒，不含 Cargo 和 Pixi 启动。对照版为 `000028a` 同一编译器源码对应的旧二进制，设置 `DEOX_BASELINE` 可指定旧版路径。

|操作|原始构建|跳过函数体|使用清单跳过整个模块|
|---|---:|---:|---:|
|check|12.70|3.88|0.63|
|输出 LLVM IR|13.49|4.36|0.80|
|Debug 可执行文件|25.15|15.85|11.03|

此基准衡量未用代码的开销，不能代表一万行全部可达的应用或 GUI 刷新耗时。
