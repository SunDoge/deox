# 按需编译与开发状态快照

## 配置和检查

`build::debug` 和 `build::release` 是互斥的编译期布尔值。默认 `check` 和 `build -O0` 使用 debug，`-O2`、`-Os`、`-Oz` 使用 release。可通过 `--profile debug` 或 `--profile release` 独立选择配置。生成绑定和二进制时请使用同一配置。

```deox
comptime if build::debug {
    import app::inspector;
}

fn main() -> i32 {
    comptime if build::debug { inspector::inspect() }
    42
}
```

顶层和函数体都使用 `comptime if build::debug`、`comptime if build::release` 或 `comptime if build::test`。预选只识别这些直接的配置条件。未选中的代码仍需能分词、花括号配对，不读取其中的模块，也不解析或检查相应函数体。其他 `comptime if` 在定义处检查两个分支，特化时只展开选中的分支。配置参与缓存键。

```sh
pixi run target/debug/deox check examples/restart.dx --all
pixi run target/debug/deox check examples/restart.dx --all --profile release
pixi run target/debug/deox build examples/restart.dx -O2 --profile debug --timings -o target/restart
```

普通 `build` 和 `check` 先登记签名。编译器从 main、export、析构等入口按名字追踪调用，跳过确定不需要的函数体。对同名方法保守地检查所有候选。特化时按解析后的具体调用收集实例。生成 LLVM IR 前再次追踪 MIR、记录字段、析构、协程、字符串和内存运行库。用 `--timings` 查看 `deferred bodies` 和 `MIR functions skipped`。

普通检查可能漏掉未使用函数里的错误和引用警告。CI 可分别对两种配置运行 `check --all --strict`。它会检查当前配置下全部导入和函数体，泛型仍只特化实际发生的调用。Rust API 的 `Sources::load` 保留默认的完整检查行为，`Sources::configured(path, src, debug, all)` 可指定策略。

## 显式引入模块

```deox
import std::core;
import app::theme;

fn main() -> i32 {
    core::unwrap_or(core::Option::Some(42), 0)
}
```

普通构建根据当前配置中的 `模块名::成员` 引用加载文件。上例跳过 theme，`check --all` 会读取它。未调用的函数体中出现的引用也可能触发加载。只在调试时使用的模块可以通过顶层配置条件排除。文件间的名字不会自动传递，见[模块与包](modules.md)。

## 开发状态快照

```deox
import std::memory as mem;

#[persist]
struct State {
    #[rename("count")] total: i32,
    query: mem::String,
    #[transient] texture: u64,
}
```

debug 配置下编译器为非泛型结构体生成 `save(&self) -> Vec<u8>` 和 `restore(&mut self, data: &[u8]) -> bool`。宿主负责在重启前保存字节，在新程序里创建默认状态，再调用 restore。示例见 [restart.dx](../examples/restart.dx)。[集成测试](../crates/deox/tests/demand.rs) 在两个不同的原生程序之间传递快照，覆盖字段变化和无效数据。没有自动写盘或重启窗口。

支持 i32、i64、u8、u32、usize、u64、f32、f64、bool 和 String。临时字段可标注 `#[transient]`。字段名变更后用 `#[rename("旧名")]` 固定旧键。新字段、类型改变的字段和临时字段保留当前值。删除字段及顺序变更不影响其他字段。restore 在修改状态前验证长度、标量范围和 UTF-8，失败返回 false。字符串按 UTF-8 重建，分配器、指针和内存布局不进入快照。

debug 配置下，`--emit rust` 为入口文件中的每个持久化结构体生成 `__deox_persist::结构体名`，类型为 `&[&str]`。键和 `save` 共用同一份定义，包含固定后的字段名和类型，跳过临时字段。宿主可以据此构造仅含指定字段的快照，第一次调用就把它传给 Deox。示例见 [Plico 原生预览](plico.md)。release 绑定不包含这份元数据。

格式头为字节 `44 58 01`（十六进制）。每项包含一字节键长、`结构名.字段名:类型`、四字节小端负载长度和负载。浮点按原始位模式保存，浮点和整数均用小端序，usize 以 8 字节保存，bool 用 0 或 1。适用于本地开发状态，宿主应限制输入大小。release 配置不生成方法，也不通过派生引入 persist 模块，调用处应放在调试条件中。

## 函数缓存和基准

```sh
pixi run target/debug/deox build examples/restart.dx --cache-dir target/objects --function-cache --timings -o target/restart
pixi run demand-bench
```

原生 Debug 项目和测试默认使用最近一次构建的快照。批量 LLVM 后端按剪枝和特化后实际生成的函数数目选择粒度，超过 128 个定义时自动分组。显式使用 `--function-cache --cache-dir DIR` 可将分界提高到 4096 个定义。拆分额外增加超过 64 MiB IR 时也会分组。源码变化时仍要运行前端。未引用的声明、布局和字符串不会使整批函数失效。详见[增量规则与实测](incremental.md)。

Linux x86-64，Release 编译器。主文件返回 42，对比在入口内放入 2000 个未调用的五行函数和把它们放进未引用模块。先预热一次，然后独立启动 9 次取中位数，关闭 Deox 缓存。数字均为毫秒，不含 Cargo 和 Pixi 启动。

|操作|入口内跳过函数体|跳过未引用模块|
|---|---:|---:|
|check|4.02|0.52|
|输出 LLVM IR|4.17|0.70|
|Debug 可执行文件|12.41|7.64|

此基准衡量未用代码的开销，不能代表一万行全部可达的应用或 GUI 刷新耗时。
