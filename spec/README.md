# Deox 0.1 规范

以下基础规则按阶段扩展，新增能力及适用边界见各阶段文档。

|阶段|规则|主要测试|
|---|---|---|
|M2|[移动、循环和析构](resources.md)|crates/deox/tests/resources.rs|
|M3|[引用、切片与独立检查](views.md)|crates/deox/tests/views.rs|
|M4|[Trait、约束与实例化](generics.md)|crates/deox/tests/generics.rs|
|M5|[枚举、包与库](modules.md)|crates/deox/tests/modules.rs|
|M6|[编译期求值](comptime.md)|crates/deox/tests/comptime.rs|
|M7|[后端与回退](backend.md)|crates/deox/tests/backend.rs、scripts/compare.py|
|M8|[增量缓存与测量决策](incremental.md)|crates/deox/tests/cache.rs、scripts/incremental.py|
|语法|[表达式与控制流](syntax.md)|crates/deox/tests/modern.rs|
|内存|[分配器、容器和原地构造](memory.md)|tests/memory、crates/deox/tests/resources.rs、scripts/memory-check.sh|
|标准库|[UTF-8 和流式 I/O](text-io.md)|tests/std、crates/deox/tests/stdlib.rs、scripts/std-check.sh|
|系统接口|[非空指针、C 头文件与链接](cffi.md)|crates/deox/tests/cffi.rs、crates/deox-bindgen/tests/header.rs、scripts/cffi-check.sh|
|WebAssembly|[WASI 与 JS 互操作](wasm.md)|crates/deox/tests/wasm.rs、scripts/wasm-check.sh|
|桌面 GUI|[Plico 开发与原生发布](plico.md)|scripts/plico_test.py、crates/deox-plico、packages/plico|
|编译策略|[按需编译与状态恢复](demand.md)|crates/deox/tests/demand.rs、crates/deox/tests/fast_build.rs|
|编译速度|[wgpu 规模的合成程序实测](scale.md)|scripts/scale_bench.py、scripts/graphics_scale.py|

## M0–M1 单文件基础规则


每个文件是一个模块。Deox 用例在根目录 tests/ 下，Rust 测试在 crates/deox-compiler/tests/ 和 crates/deox/tests/ 下。用 cargo test 运行。

|规则|行为及正常例|边界和错误|测试|
|---|---|---|---|
|LEX-01|UTF-8，ASCII 标识符 [A-Za-z_][A-Za-z_0-9]*，如 x_2。// 注释到行末。token 记录文件号和半开字节区间。|注释可以含中文。未知字符、非法编码拒绝。|frontend.rs|
|SYN-01|fn f(x: i32) -> bool { let mut y = x; y == 1 }。参数显式标注，返回类型默认 ()，局部可标注或从初值推断。|内层可遮蔽，当前层不能重名。只可写 mut 绑定，否则 E0101。未知名字 E0102。|frontend.rs, fail/immutable.dx, fail/name.dx|
|SYN-02|换行视为空白。导入、类型别名、方法原型、绑定、赋值、跳转和普通表达式语句以分号结束。|尾表达式保留值，分号丢弃值。无返回值的独立控制流块和尾随闭包调用可省略分号。见[语句与分号](syntax.md#语句与分号)。|run/semicolons.dx, fail/missing.dx, frontend.rs|
|EXPR-01|十进制 0 至 2147483647、true、false、局部、括号、具名调用、if c { x } else { y }。调用优先于左结合 +，再是 ==。|禁止连续 ==，字面量越界、缺 else、表达式中赋值都报错。|frontend.rs, run/wrap.dx|
|TYPE-01|先收集签名，允许前向和递归调用。算术要求同型数值，== 要求同类标量。调用实参个数和类型须匹配 (E0103)。|条件要求 bool (E0104)，分支同型 (E0105)，已返回路径不参与合流。所有可达出口须返回声明类型，缺值 E0106。无隐式转换。|fail/, run/branches.dx|
|EVAL-01|参数、操作数从左至右各执行一次，读取时复制标量到临时值，表达式结束即可丢弃。if 只执行选中分支，return 立即退出当前函数。|32 位加法回绕，无溢出陷阱。无资源、析构或展开。|run/wrap.dx, run/order.dx, mir/|
|ABI-01|唯一入口 fn main() -> i32，其他函数仅模块内可见。|无稳定 ABI。入口错误、前端错误、MIR 校验或后端失败均非零退出，保留已有输出。|frontend.rs, native.rs, mir/|
