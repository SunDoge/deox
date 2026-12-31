# 编译期求值与特化

## 泛型和编译期展开

泛型负责类型抽象、约束和推断。需要按类型复用同一段逻辑时，声明 `<T>` 或 `<T: Trait>` 即可。影响实例的标量值也放在尖括号中，例如 `<T, comptime N: usize>`。普通函数不接受第二种类型形参写法 `comptime T: type`。

`comptime` 用来处理常见的宏任务，例如检查布局、裁剪分支、按字段展开重复代码。下面的 `print_layout` 用泛型接收结构体类型。编译器为 `Size` 的两个字段各展开一次打印调用，实际输出发生在运行时。

```deox
import std::io;

struct Size { width: f32, height: f32 }

fn print_layout<T>() {
    comptime for field in #fields(T) {
        io::println("{} = {} bytes", field.name, field.size);
    }
}

fn main() -> i32 {
    print_layout::<Size>();
    0
}
```

这段程序依次输出 `width = 4 bytes` 和 `height = 4 bytes`。展开沿用普通表达式的类型检查，当前无法拼接标识符或任意生成声明。

## 值与控制流

- CT-01 `comptime { ... }` 在类型检查后求出数值标量、bool 或 ()。花括号必须保留。允许标量常量、局部绑定、赋值、判断、循环和 `comptime fn` 调用。定宽整数加减乘回绕，usize 运算溢出和越界转换报错。求值器不读取运行时局部，不执行外部调用、指针、资源或 I/O 操作。编译期块中的变量不占用运行时栈槽。
- CT-02 函数前的 `#[expr]` 是布尔编译期断言，可使用类型参数和编译期值参数。失败拒绝该实例。普通函数调用仍按运行时调用处理，`comptime fn` 标明可供求值器调用。
- CT-03 `comptime if predicate { a } else { b }` 在定义处检查两个分支，在特化时先求值条件，再收集选中分支的调用。未选分支不会触发递归特化。条件不能访问运行时变量，分支可以。直接的 `same_type::<T, i32>()` 判断在真分支提供类型等式。编译期选分支只写 `comptime if`。若还需要运行时条件，先写 `let enabled = comptime { feature() };`，再写 `if enabled && ready { ... }`。
- CT-04 求值缓存键包含目标、定义 ID、类型与编译期值的完整绑定以及本次求值的标量实参。浮点缓存键使用原始位模式，区分正负零。每个求值器最多执行 100000 步，调用深度最多 64。类型函数条件在声明解析阶段单独计步。递归循环、超限和断言失败均报错。

## 参数与缓存

```deox
struct Buffer<T, comptime N: usize> { data: [T; N] }

fn length<T, comptime N: usize>(b: Buffer<T, N>) -> usize { N }

fn add<comptime K: i32>(x: i32) -> i32 { x + K }

fn main() -> i32 {
    let b = Buffer([1, 2]);
    assert(length(b) == 2);
    assert(add::<comptime { 1 + 1 }>(1) == 3);
    add::<2>(40)
}
```

- CT-05 尖括号内可以混合类型参数和数值、bool 值参数。显式实参支持类型、整数、浮点、布尔字面量和外层参数转发。无后缀数值按形参类型和目标平台宽度检查，带后缀时必须与形参类型一致。可以从数组长度、结构体或枚举的实参推导值。数组长度形参必须为 usize，多个推导来源必须一致。数组元素在具体化后必须满足 Copy。
- CT-06 普通函数和 `comptime fn` 的类型形参写为 `<T>`，常量形参写为 `<comptime N: usize>`。圆括号只放普通参数。显式调用按声明顺序提供全部具名形参，例如 `first::<i32, 2>(xs)`。要传入计算结果，在函数的尖括号里写 `comptime { ... }`。块在调用方的作用域中检查，选中该调用后才求值。若值也能从参数或返回值上下文推导，求值结果必须与之相等。返回类型依赖尚未求出的常量时，需要字面量、外层常量形参或足以推导它的类型信息。
- CT-07 函数实例以定义 ID 和按声明顺序归一化的类型、编译期值为键。普通运行时实参不参与特化，编译期参数不进入运行时 ABI。泛型模板只检查一次。同一编译中，`add::<comptime { 1 + 1 }>(1)` 和 `add::<2>(40)` 共享实例。函数实例最多 16384 个，展开深度上限 64。只在常量求值中使用的泛型函数可直接解释模板，不需要请求运行时实例。实例及求值缓存只在本次编译内有效。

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

- CT-08 返回 `type` 的类型函数在类型位置使用，所有参数都是编译期参数，写在圆括号内并逐个标注 `comptime`。类型函数必须先定义后使用，返回已有类型或其组合，按实参缓存展开结果。条件类型函数要求具体实参，条件允许参数、标量字面量和二元运算。暂不支持在函数体内生成新的具名类型。
- CT-09 `size_of::<T>()` 和 `align_of::<T>()` 返回 i32 字节数。`same_type::<A,B>()`、`is_copy::<T>()` 和 `is_movable::<T>()` 返回 bool。布局循环或布局过大报错。
- CT-10 `field_count::<T>()` 和 `comptime for field in #fields(T) { ... }` 仅接受普通结构体，排除枚举和不透明存储类型。字段按声明顺序展开。`field.index` 是从零开始的 i32，`field.size` 是字段本身的 i32 字节数，不含字段间填充。`field.name` 在生成的运行时代码中是 UTF-8 字节切片。循环体返回 ()，可以包含运行时语句。元数据不提供动态字段取值。字段展开和尾随回调共用 4096 次展开预算。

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

## 按具体类型检查函数体

普通泛型在定义处检查函数体。需要按具体字段类型生成不同操作时，给只有类型参数的普通自由函数加上 `#[specialize]`。它仍是运行时函数，输入可以来自网络、文件等运行时数据。编译器按函数和具体类型实参复用实例，只检查选中的反射分支。调用点必须能确定全部类型，转发未定类型的上层泛型函数也需要标记。普通函数调用和 `comptime fn` 调用的写法保持不变。

`#fields(T)` 是编译器提供的字段枚举操作。原先的 `in fields(T)` 改写为 `in #fields(T)`。普通元数据循环仍可用在普通泛型函数中。在 `#[specialize]` 中还可以使用以下操作。

- 在 `comptime if` 的直接条件中，`#same_type::<T, U>()` 比较完整类型，`#same_head::<T, U>()` 比较结构体或枚举定义，忽略类型参数。`#is_number::<T>()` 和 `#is_float::<T>()` 判断内建数字和浮点类型。可以用 `else comptime if` 串联。
- `#field_ref(f, value)` 从局部绑定 `value: &T` 取得当前字段的共享引用。显式泛型调用可使用 `#field_type(f)` 作为字段类型，用 `#element_type(T)` 提取单个类型实参。
- `comptime init f in #fields(T) { ... }` 按声明顺序生成各字段的初始化表达式。每次的结果必须匹配该字段类型。若后面的表达式通过 `?` 提前退出，已完成的字段按局部变量规则析构。仅支持可移动、没有自定义析构钩子的普通结构体。字段访问遵循函数定义处的可见性。
- 单次编译最多生成 4096 个此类实例，实例依赖深度上限为 64，特化函数内的字段展开另有 4096 次预算。包含此类模板的程序暂时跳过前端逐函数检查点复用，仍可使用构建缓存。

## 自定义字段属性

字段可以同时携带多个库的属性，写在 `pub` 和字段名之前。命名空间和键是标识符，无需导入同名模块或注册到编译器。编译器支持标记 `#[searchable]`、开关和字符串字面量。一个字段上可以多次使用同一命名空间，但不能重复同一个键。库自行决定哪些键有意义。

```deox
struct Account {
    #[db(column = "account_id", primary_key)]
    #[ui(label = "编号")]
    pub id: u64
}

#[specialize]
fn describe<T>() {
    comptime for f in #fields(T) {
        let label = #attr(f, "ui", "label", f.name);
        comptime if #has_attr(f, "db", "primary_key") {
            let column = #attr(f, "db", "column");
            io::println("{} -> {}", label, column);
        }
    }
}
```

属性查询适用于 `#[specialize]` 中的 `comptime for` 和 `comptime init`，遵守字段可见性。查询的命名空间和键必须是字符串字面量。

| 写法 | 行为 |
| --- | --- |
| `#has_attr(f, "ui")` | 检查标记或命名空间是否存在，返回 bool |
| `#has_attr(f, "db", "primary_key")` | 检查指定的键或开关，可直接用于 `comptime if`，未选分支不参与类型检查 |
| `#attr(f, "db", "column")` | 取字符串值，类型是 `&[u8]`。键不存在或只有开关时报告 E0606 |
| `#attr(f, "db", "column", f.name)` | 仅在缺少键时展开默认值。可传字段名、字符串字面量或另一个 `#attr` 查询 |
| `#unique(f.name)` | 返回原值，检查当前最内层字段展开中同一调用点的字符串是否重复。支持字符串字面量、字段名和 `#attr` 的结果 |

`f.name` 始终表示源码字段名。原先的 `f.serde_name` 已移除，读取序列化名称可用 `#attr(f, "serde", "rename", f.name)`。标准库在 [serde.dx](../lib/serde.dx) 中使用 `#unique(#attr(f, "serde", "rename", f.name))`，防止两个字段写入同一个键。未被查询的属性值不生成运行时元数据。

完整用例见 [自定义字段属性](../examples/field_attrs.dx) 和 [JSON 用户结构体](../examples/json.dx)。
