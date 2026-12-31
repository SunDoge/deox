# M4 受限泛型

- GEN-01 fn digest<T: Hash>(x: &T) -> u64 { x.hash() } 在定义处按声明约束检查一次，未调用也拒绝未知操作。泛型结构体通过位置或具名字段推断实参，函数通过实参结构匹配推断，可用 f::<T>(x) 显式给出实参。不从 impl 反推。类型别名先透明展开，循环拒绝。
- TRAIT-01 trait Hash { fn hash(&self) -> u64 } 通过 impl Hash for Image 提供唯一实现。参数化实现仅匹配具名外层和互异的直接形参。冲突、缺方法、重复签名和特例拒绝。内置 Drop 和 Copy 同样必须显式实现，不允许重叠。普通方法优先，多个同名 Trait 需用 Hash::hash(&x) 限定。按值接收者遵循 OWN-01，点调用可自动借用接收者。普通函数与 Trait::method 仍需显式借用普通值。对已有的可写引用，重借用由特化前的形参声明决定，见 [REF-03](views.md)。
- SOLVE-01 参数目标只查当前函数 bounds。具体目标按 Trait 和外层类型索引，递归只访问严格更小的直接实参。缓存成功和失败，版本随实现表生命周期失效。保留访问标记、深度限制和失败链。缺少 Image 实现时报告 Vec<Option<Image>> 到 Image 的完整链。
- MONO-01 按定义号、类型实参和编译期值实参生成实例，方法槽在实例化时绑定。递归同实例可复用，持续扩张和过多实例拒绝。运行时实参从左到右求值一次，临时值、返回和退出按具体类型执行 M2 规则。--timings 独立统计约束查询、命中、泛型体检查、实例和 IR 字节。

## 常量泛型

类型形参写成 `T` 或 `T: Trait`，标量常量形参写成 `comptime N: usize`。两者共享声明顺序和实例缓存。调用普通函数时，字面量、外层形参和计算出的常量都通过 `::<...>` 传入，例如 `first::<i32, 2>(xs)`。数组长度也能从实参推断。见[常量求值与特化](comptime.md#参数与缓存)。

## 参数位置的 impl Trait

普通函数和固有方法可以把约束直接写在参数上，例如 `fn draw(id: impl WidgetKey, value: impl Copy + Move)`。每个 `impl` 都引入独立的匿名类型参数，调用端从实参推导，编译器沿用命名泛型的约束检查和静态分发。显式 `::<...>` 只填写命名参数。若两个参数必须同型，使用 `fn pair<T: WidgetKey>(a: T, b: T)`。闭包仍用 `impl Fn(...)` 或 `impl FnMut(...)`，普通 trait 的返回约束见下文。

测试见 [generics.rs](../crates/deox/tests/generics.rs)。

## 数值约束

函数可用内建约束 Number 和 Float。Number 接受所有整数和浮点数，Float 只接受 f32 和 f64。Float 蕴含 Number，Number 蕴含 Copy 和 Move。两者允许同型的比较和基本算术，不开放整数专用的位运算。数值字面量在特化时按目标类型检查范围。对于所有参数都是同一个数值类型参数的函数，已知类型的实参也能为前面的字面量提供类型信息。

[math.dx](../lib/math.dx) 用普通泛型函数提供 min、max、clamp 和 lerp。同一个 comptime fn 可以接收运行时参数，也可以在 comptime 中调用。内建操作保留绝对值、取整、平方根和位转换。[render.dx](../lib/render.dx) 使用编译期分支选择具体的数字格式化算法。

## where 与 Trait 默认方法

普通函数可以在返回类型后写 `where T: Read + Move, U: Write`。实现块在目标类型后写 `impl<T> Score for Wrap<T> where T: Score`。这些约束与参数列表里的约束合并，使用同一个求解器。仅接受已声明的命名类型参数。重复约束和对编译期值参数添加约束均报 E0401。

```deox
trait Score {
    fn raw(&self) -> i32;
    fn score(&self) -> i32 { self.raw() + 1 }
}

fn read<T>(value: &T) -> i32 where T: Score {
    value.score()
}
```

有方法体的声明提供默认实现，可调用同一个 Trait 的其他方法。每个实现可以按原签名覆盖。默认方法共享一份带 `Self: Score` 约束的泛型定义，按需特化。[Write::flush](../lib/io.dx) 默认直接返回成功，缓冲写入器应覆盖它。

## 具名闭包参数和 Owned

当闭包类型也出现在存储类型中，可以声明 `fn run<R, F: FnMut() -> R>(work: F) -> R { work() }`。Fn 与 FnMut 使用现有的闭包签名推导和单态化机制。末参数为具名闭包时也可显式标记 `#[trailing]`。

内置约束 `Owned` 检查值中是否含有引用或切片。可用 `where F: Owned` 对闭包的捕获环境施加约束。[线程 API](thread.md) 使用它限制跨线程借用。裸指针与宿主资源的线程安全仍由调用方检查。

## 关联类型与返回约束

```deox
trait Source {
    type Item;
    fn next(&mut self) -> core::Option<Self::Item>;
}

fn first<T, S: Source<Item = T>>(source: &mut S) -> core::Option<S::Item> {
    source.next()
}
```

trait 先声明关联类型，再声明方法。实现体在方法之前写 `type Item = i32;`。编译器检查每个实现的类型集合及方法签名。泛型函数在约束里显式写等式，形如 `S: Source<Item = T>`，具体调用可从 S 推导 T。此阶段不支持关联类型的默认值、泛型关联类型、含关联类型的 trait 默认方法或无等式的泛型投影。

普通自由函数可返回 `impl Source<Item = i32>`，由函数尾表达式确定一个具体类型，按声明检查约束并静态分发。它复用返回闭包的依赖排序，调用端仍能看到具体类型。当前没有类型隐藏或动态分发保证，不能在不同路径返回不同实现。

`std::iter::Iterator` 遵循相同协议。具名迭代器可直接用于 for，或通过 `iter::pull(it)` 接入现有的闭包适配器。参见 [迭代器测试](../tests/std/iter.dx)。
