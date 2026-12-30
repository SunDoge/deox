# 编译期求值与特化

## 值与控制流

- CT-01 `comptime(expr)` 和 `comptime { ... }` 在类型检查后求出数值标量、bool 或 ()。允许标量常量、局部绑定、赋值、判断、循环和 `comptime fn` 调用。定宽整数加减乘回绕，usize 运算溢出和越界转换报错。求值器不读取运行时局部，不执行外部调用、指针、资源或 I/O 操作。编译期块中的变量不占用运行时栈槽。
- CT-02 函数前的 `#[expr]` 是布尔编译期断言，可使用类型参数和编译期值参数。失败拒绝该实例。普通函数调用仍按运行时调用处理，`comptime fn` 标明可供求值器调用。
- CT-03 `comptime if predicate { a } else { b }` 在定义处检查两个分支，在特化时先求值条件，再收集选中分支的调用。未选分支不会触发递归特化。条件不能访问运行时变量，分支可以。直接的 `same_type::<T, i32>()` 判断在真分支提供类型等式。
- CT-04 求值缓存键包含目标、定义 ID、类型与编译期值的完整绑定以及本次求值的标量实参。浮点缓存键使用原始位模式，区分正负零。每个求值器最多执行 100000 步，调用深度最多 64。类型函数条件在声明解析阶段单独计步。递归循环、超限和断言失败均报错。

## 参数与缓存

```deox
struct Buffer<T, comptime N: usize> { data: [T; N] }

fn length<T, comptime N: usize>(b: Buffer<T, N>) -> usize { N }

fn add(x: i32, comptime k: i32) -> i32 { x + k }

fn main() -> i32 {
    let b = Buffer([1, 2]);
    assert(length(b) == 2);
    add(40, 1 + 1)
}
```

- CT-05 尖括号内可以混合类型参数和数值、bool 值参数。显式实参支持类型、整数、浮点、布尔字面量和外层参数转发。可以从数组长度、结构体或枚举的实参推导值。数组长度形参必须为 usize，多个推导来源必须一致。数组元素在具体化后必须满足 Copy。
- CT-06 普通顶层函数的圆括号内可写 `comptime k: i32` 等标量参数，调用时在对应位置提供常量表达式。参数参与签名中的依赖类型时应提供字面量或转发参数。类型参数 `comptime T: type` 等价于 `<T>`，放在位置值参数之前，通过推导或 `::<T>` 指定。方法和异步函数暂不支持新增位置值参数。
- CT-07 函数实例以定义 ID 和按声明顺序归一化的类型、编译期值为键。普通运行时实参不参与特化，编译期参数不进入运行时 ABI。泛型模板只检查一次。同一编译中，`add(1, 1 + 1)` 和 `add(40, 2)` 共享实例。函数实例最多 16384 个，展开深度上限 64。只在常量求值中使用的泛型函数可直接解释模板，不需要请求运行时实例。实例及求值缓存只在本次编译内有效。

## 类型函数和静态反射

```deox
fn UInt(comptime bits: usize) -> type {
    comptime if bits <= 8 { u8 } else { u64 }
}

fn Storage(comptime T: type, comptime N: usize) -> type { [T; N] }

fn main() -> i32 {
    comptime {
        assert(size_of::<Storage(UInt(8), 42)>() == 42);
    }
    42
}
```

- CT-08 类型函数必须先定义后使用，返回已有类型或其组合，在类型位置按实参缓存展开结果。条件类型函数要求具体实参，条件允许参数、标量字面量和二元运算。暂不支持在函数体内生成新的具名类型。
- CT-09 `size_of::<T>()` 和 `align_of::<T>()` 返回 i32 字节数。`same_type::<A,B>()`、`is_copy::<T>()` 和 `is_movable::<T>()` 返回 bool。布局循环或布局过大报错。
- CT-10 `field_count::<T>()` 和 `comptime for field in fields(T) { ... }` 仅接受普通结构体，排除枚举和不透明存储类型。字段按声明顺序展开。`field.index` 是从零开始的 i32，`field.size` 是字段本身的 i32 字节数，不含字段间填充。`field.name` 在生成的运行时代码中是 UTF-8 字节切片。循环体返回 ()，可以包含运行时语句。元数据不提供动态字段取值。字段展开和尾随回调共用 4096 次展开预算。

## 调用点与组件

```deox
comptime fn order(module: u64, caller: u64, callee: u64, ordinal: u32) -> u64 {
    u64(ordinal) + 1u64
}

#[caller_site(order)]
fn index() -> u64 { caller_site() }

fn main() -> i32 {
    assert(index() == 1u64);
    assert(index() == 2u64);
    42
}
```

- CT-11 普通函数和固有方法可用 `#[caller_site]` 请求调用点标识。函数体用 `caller_site()` 读取隐式传入的 u64。编译器在调用处生成常量，调用者无需手填参数。这个值按普通参数传递，同一类型的多次调用共用一个函数实例。
- CT-12 默认标识来自逻辑模块、调用方定义、被调方定义和该调用方中对同一被调方的序号。序号从 0 开始，闭包沿用外层计数。文件绝对路径、行列号、内部定义编号、运行时参数和泛型实参均不参与。相同调用点在循环内重复执行时得到同一值。改变同类调用的顺序可能改变标识。
- CT-13 `#[caller_site(mapper)]` 使用上例签名的无泛型 `comptime fn`。前三个参数依次为调用方模块、调用方函数和已限定被调方的 u64 哈希。最后一个参数是 u32 序号。映射只在编译期执行。上例只演示序号，在多个调用方之间可能重复。
- CT-14 `#[component]` 和 `#[component(mapper)]` 还会在函数体内建立作用域。上下文类型为 `&mut T`，T 实现 [std::component::ComponentScope](../lib/component.dx)。普通函数的第一个参数是上下文。方法用 `&mut self` 自身作上下文，或在 `self`、`&self` 后紧跟上下文参数，例如 `fn show(self, ui: &mut Ui)`。进入时调用 `enter_component`，正常退出、提前 return 或通过 `?` 传播错误时，作用域守卫的 Drop 调用 `leave_component`。组件属性用于运行时函数，不能与 `#[caller_site]` 叠加。见 [Plico 示例](plico.md) 和 [调用点测试](../crates/deox/tests/caller_sites.rs)。

[可执行示例](../examples/specialize.dx) · [测试](../crates/deox/tests/comptime.rs)

## 编译速度复测

构建两个 release 编译器后运行 `python3 scripts/specialize.py 旧编译器路径 新编译器路径`。脚本交替启动两个编译器，各预热三次后报告 31 次 `deox check` 墙钟耗时中位数。包含启动、读取源码、类型检查、特化和 MIR 分析，不包含 LLVM 代码生成及链接。最后一个输入使用新增语法，只在新编译器上测量。
