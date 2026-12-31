# 表达式与控制流

完整程序见 [modern.dx](../examples/modern.dx)，正反例见 [modern.rs](../crates/deox/tests/modern.rs)。

## 语句与分号

换行和空格一样分隔词法单元。`//` 注释到行尾结束。把 `let n = 44 - 2;` 中的减号移到下一行，结果仍然是 42。

```deox
fn choose(ready: bool) -> i32 {
    let x = if ready { 42 } else { 0 };
    if x == 0 { return 1; }
    x
}
```

分号结束整条语句。判断是否需要分号时，先看最外层的语法。

| 写法 | 结尾规则 |
| --- | --- |
| `import std::core;`、`type Count = i32;`、trait 方法原型、外部函数和不透明类型声明 | 必须写 `;` |
| `let x = …;`、`let … else { … };`、`x = …;`、`x += …;` | 必须写 `;`，右侧可以是 `if`、`match`、`try` 或尾随闭包调用 |
| `return;`、`return x;`、`break;`、`continue;` | 必须写 `;`，紧接右花括号时也一样 |
| 普通表达式语句，如 `draw();` | 用 `;` 丢弃结果。块末尾不带分号的表达式提供块的值 |
| 独立的 `if`、`if let`、`match`、`comptime` 等控制流块 | 结果为 `()` 或所有路径都跳出时可省略 `;`。丢弃其他值时必须加 `;`，包括 `try` 块的结果 |
| `while`、`for` 和独立的[尾随闭包调用](#尾随闭包) | 可以省略 `;`。即使调用有返回值，后面还有语句时也能直接结束调用 |

条件分支可以写成 `if … { … } else if … { … } else { … }`，也可以混用 `if let`。最后一个块之后的运算符作用于整条条件表达式。

独立块后可以直接接下一条语句，包括以 `*p =` 开头的写入。`.` 成员访问和 `?` 会继续前面的表达式。需要对语句开头的块结果做运算、调用或索引时，先用圆括号分组，例如 `(if ready { 44 } else { 2 }) - 2`。在赋值右侧等值位置可以直接续写运算，例如 `let n = if ready { 44 } else { 2 } - 2;`。

`match` 的表达式分支之间用逗号分隔。花括号包裹的分支和最后一个分支可省略逗号。

## 路径和实例

模块、类型、Trait 和变体之间使用 `::`。实例的字段和方法使用 `.`。模块与同名局部值可以共存。编译器只将路径用作模块依赖，访问值的字段不会触发模块加载。构建属性也写成路径，如 `build::debug`。

```deox
import std::memory as mem;
import std::core;

fn main()->i32 {
    let mut v = mem::Vec::<i32>::new();
    v.push(42);
    match v.pop() {
        core::Option::Some(n) => n,
        core::Option::None => 0
    }
}
```

构造变体与匹配变体都要写明枚举类型。无载荷变体用 `core::Option::<i32>::None()` 构造，模式写 `core::Option::None`。类型实参放在类型名之后，函数实参放在函数名之后。旧的点式模块路径、点式关联调用、隐式变体和把枚举参数写到变体名后的形式均不再接受。

## 非空与可选值

所有类型都没有隐式的空值。`null` 是保留字，不能用作表达式。整数 `0` 不能转换成指针或引用。需要表达缺失时，写 `core::Option<T>`，其中 `T` 可以是普通值、引用、切片或指针。空字符串和空切片仍是值，`Some("")` 和 `None()` 可以明确区分。

```deox
import std::core;

fn next(count:core::Option<&i32>) -> core::Option<i32> {
    let n = count?;
    core::Option::Some(*n + 1)
}

fn main() -> i32 {
    let n = 41;
    let none:core::Option<&i32> = core::Option::None();
    assert(core::unwrap_or(next(none), 0) == 0);
    core::unwrap_or(next(core::Option::Some(&n)), 0)
}
```

`count?` 在 `None` 分支提前返回，在 `Some` 分支取出 `&i32`。也可用 `match`、`if let` 和 `let … else` 显式处理不同分支。`T` 和 `core::Option<T>` 之间没有隐式转换。直接写 `*count` 会在编译期报错。

非空规则和[借用有效期](views.md)分别检查。把引用装进 `Option` 不会延长被引用对象的生命周期。与 C 互操作时，可空的地址使用[单指针布局](cffi.md#地址与空值)。

## 等待任务

在异步函数或异步方法中，`.await` 等待左侧的任务，返回任务的结果。它和其他后缀操作从左到右结合，优先级高于二元运算。后缀可在新行用点继续，`.{ ... }` 仍然能单独开始一个记录表达式。

```deox
let value = request(input)
    .await?
    .value();
let mut task = read();
let n = task.await + 1;
```

`await` 是保留字。只接受 `expr.await`，旧的前缀调用和 `expr.await()` 均报 E0701。命名任务需要可变绑定，等待时按可变引用访问原帧。状态、取消和结果所有权见[异步互操作](async.md)。

异步函数和异步方法中可以用 `select { value = read() => value, _ = timeout() => 0 }` 等待首个就绪任务。至少需要一个分支。分支体可写表达式或代码块。表达式之间用逗号分隔，块后和末尾的逗号可省略。作为 `let` 右值时，整个语句以分号结束。单独写返回单元的 `select` 块时可以省略分号。`select` 在这里是上下文关键字，普通的 `select(...)` 调用不受影响。直接用作 `if`、`while` 条件或 `match` 输入时，给整个 `select` 表达式加括号，避免与名为 `select` 的变量混淆。详见[轮询顺序和取消规则](async.md#原生-select)。

## 调用与泛型

类型位置写 `Vec<Pixel>`，声明写 `fn id<T>(x: T) -> T`。表达式显式指定泛型实参时必须写 `::<...>`。能推断实参时可以直接写 `id(42)`。

```deox
let mut pixels: Vec<Pixel> = Vec::<Pixel>::new_in(allocator());
let n = id::<usize>(42);
let item = Box::<Pixel>::init_in(allocator()) [] || { Pixel { red: 1, green: 2 } };
```

表达式中的 `<` 不根据空格猜测泛型调用。`both(lo<hi,hi>(lo))` 的两个实参都是比较表达式。

点调用根据方法签名自动借用接收者。调用 `&mut self` 方法需要可写位置，按值方法仍遵守移动规则。传普通值给引用参数时仍需显式借用。已有的 `&mut T` 局部绑定传给声明为 `&mut T` 的形参时会[自动重借用](views.md)，可连续调用 `a.show(ui)`、`b.show(ui)`。只有声明标记了 `#[trailing]` 的函数和方法允许尾随 lambda。

函数和回调签名省略返回类型时默认返回 `()`。用 `return;` 提前返回 `()`。带值的 `return` 允许在关键字和表达式之间换行。

## 类型上下文与更新

局部标注、返回类型、已知参数和字段类型可以为字面量、枚举和记录提供上下文。不会从后续语句倒推局部变量类型。

```deox
let red: u8 = 0xff;
let p: Pixel = .{ red, green: 0b1010 };
let value: core::Option<Pixel> = core::Option::Some(p);
```

具名初始化也可写 `Pixel { red, green: 10 }`。同名字段省略值时取当前作用域的变量。没有期望类型的 `let x = core::Option::None();` 会报错。

整数支持十进制、十六进制、八进制、二进制和下划线分组。后缀可以是 `i8`、`i16`、`i32`、`i64`、`isize`、`u8`、`u16`、`u32`、`u64` 或 `usize`。无上下文时默认 i32。越界字面量报错。`isize` 和 `usize` 使用目标指针宽度，前者与定宽有符号整数一样在加减乘时回绕，后者检查溢出。

浮点字面量支持小数、指数和宽度后缀，例如 `1.5`、`1e-3`、`2f32` 和 `0.5f64`。无上下文时默认 f64。常量和运行时按 IEEE 浮点规则比较，NaN 与自身不相等，正负零相等。浮点除零产生无穷或 NaN，浮点余数按向零取整的商计算。位运算和移位只能用于整数。

数字类型名也用于显式转换。整数转浮点及浮点缩窄允许精度损失。浮点转整数先向零截断，再检查结果范围。NaN 和无穷不能转成整数。整数窄化和有符号性变化也检查范围。失败的必需求值在编译时报错，运行时转换失败触发陷阱。

运算优先级从高到低为一元 `- ! ~`、`* / %`、`+ -`、`<< >>`、`&`、`^`、`|`、比较（含 `is`）、`&&`、`||`。逻辑运算短路，比较不能连写。整数除数为零、有符号最小值除以或取余于 -1、移位数为负或达到位宽时，编译期求值报错，运行时触发陷阱。

可更新变量、字段、索引和解引用位置。`v[index()].red += delta()` 先定位目标并读取旧值，再求右侧，索引只执行一次。覆盖资源时新值就绪后析构旧值。不可移动对象禁止普通覆盖。

## 模式与循环

`is` 判断枚举值是否匹配指定变体，返回 `bool`。左侧只求值一次，默认共享借用，判断后仍可使用原值。也可以直接检查 `&T`、`&mut T`、字段或索引位置。

```deox
enum Event { Idle, Key(i32), Redraw, Quit }

fn handle(event: Event) -> i32 {
    if event is (Event::Idle | Event::Redraw) { return 0; }
    let Event::Key(code) = event else { return -1; };
    code
}
```

单个模式写 `value is core::Option::Some(_)` 或 `value is core::Option::None`。多个模式必须用括号包住，用单个 `|` 分隔，命中任意一项即为真。所有模式必须属于同一个枚举，不能重复，无需穷尽。带载荷的变体只允许用 `(_)` 忽略载荷。要绑定变量，用 `if let`、`let … else` 或 `match`。

`is` 只在中缀位置作为运算符，与 `==` 同级。可以写 `event is Event::Key(_) && enabled`，取反写 `!(event is Event::Quit)`。见[事件循环示例](../tests/run/is.dx)。

```deox
for i in 0..=2 {
    let core::Option::Some(p) = pixel(u8(i)) else { continue; };
    pixels.push(p);
}
for (i, p) in (&mut pixels).enumerate() {
    if i == 0 { p.red += 1; }
}
```

`if let core::Option::Some(x) = value { ... }` 在成功分支绑定载荷，可接 else。`let core::Option::Some(x) = value else { return; };` 的失败分支必须退出当前执行路径。两者支持单层枚举模式。

`..` 排除上界，`..=` 包含上界，切片也支持闭区间。整数循环起止值各求值一次，闭区间允许终点为类型最大值。

数组、切片和 Vec 支持 `&` 共享遍历和 `&mut` 可写遍历。集合的 `.enumerate()` 产生从零开始的 usize 下标。数组和切片按值读取要求元素可复制。按值遍历 Vec 消费容器，先原地反转一次，再从尾部逐个移出，保持原始访问顺序。提前退出时析构剩余元素。当前 for 直接处理这些内置类型，尚无自定义迭代器协议。

## 一等闭包

闭包用 `[捕获列表] |参数| { 函数体 }` 表示。方括号必写，无参数时写 `||`。完整例子见 [closures.dx](../examples/closures.dx)。

```deox
fn apply(f: impl Fn(i32) -> i32, x: i32) -> i32 {
    f(x)
}

fn adder(n: i32) -> impl Fn(i32) -> i32 {
    [n] |x| { n + x }
}

fn main() -> i32 {
    let plus = adder(2);
    let mut total = 0;
    let mut add = [&mut total] |x: i32| { total += x; };
    add(apply(plus, 40));
    total
}
```

|捕获|效果|
|---|---|
|`[]`|不捕获外部局部变量|
|`[x]`|创建时复制 x，要求 Copy|
|`[move x]`|取得 x 的所有权。非 Copy 值移入后原绑定失效|
|`[mut x]`|取得可修改的私有状态，修改不会写回原变量|
|`[&x]`|共享借用，在闭包内直接使用 x|
|`[&mut x]`|可写借用，修改写回原变量|

可以用逗号组合多项捕获。捕获列表按从左到右求值。外部运行时局部变量必须显式列出。闭包值按移动语义传递，调用时借用自身，允许重复调用。拥有的资源随闭包析构，调用时不能移出非 Copy 捕获。

含 `mut x` 或 `&mut x` 的闭包具有 `FnMut` 签名，局部调用需要 `let mut`。其余闭包具有 `Fn` 签名。普通自由函数可在参数和返回位置写 `impl Fn(...)` 或 `impl FnMut(...)`，Fn 可以传给要求 FnMut 的参数，反向传递会报错。闭包参数按值传入，形参 `impl FnMut` 可直接调用。返回闭包的函数使用尾表达式或末尾的 return。返回的具体类型必须唯一，编译器拒绝直接返回借用局部变量的闭包。泛型和间接引用仍受现有借用检查能力限制。

局部闭包写明参数类型，如 `[] |x: i32| { x + 1 }`。直接传给已知签名的函数或直接作为工厂尾表达式时，可以省略上下文已确定的参数类型。结果从尾表达式推断，或写成 `[] |x: i32| -> i32 { return x; }`。

每个闭包表达式有独立的匿名结构体类型。捕获存储在结构体字段中，调用复用泛型特化并直接分发，无需为环境单独分配堆内存。同一工厂在相同特化下产生的闭包可放入同一个 Vec。不同表达式即使签名相同仍有不同类型。当前不支持动态类型擦除和消费自身的 FnOnce。

## 尾随闭包

`#[trailing]` 只开启调用语法。普通函数或固有方法的最后一个参数必须声明为 `impl Fn(...)` 或 `impl FnMut(...)`。标记后仍可使用普通调用。尾随实参必须是闭包字面量，捕获列表可以在调用右括号后换行。调用括号、捕获列表和参数分隔符都必须保留。

调用以尾随闭包的 `}` 结束时，可以独立成句。在块末尾省略分号会保留调用结果，写分号则丢弃结果。普通调用 `run([] || { draw(); });` 作为语句时仍需要分号。若继续写 `.finish()` 或 `?`，按完整表达式判断结尾。闭包体内的语句遵循同样的规则。

```deox
#[trailing]
fn apply(x: i32, f: impl Fn(i32) -> i32) -> i32 { f(x) }

fn main() -> i32 {
    let offset = 2;
    let a = apply(40, [offset] |x| { x + offset });
    let b = apply(40) [offset] |x| { x + offset };
    assert(a == b);
    b
}
```

两种形式在类型检查后产生同样的调用。捕获在创建闭包时求值，函数可以保存或返回这个参数。闭包体不能挂起外层协程或跳转到外层循环。尾随语法不保证内联。无捕获、无参数的形式写作 `f() [] || { 42 }`。完整示例见 [trailing.dx](../examples/trailing.dx)。
