# M4 受限泛型

- GEN-01 fn digest<T: Hash>(x: &T) -> u64 { x.hash() } 在定义处按声明约束检查一次，未调用也拒绝未知操作。泛型结构体通过位置或具名字段推断实参，函数通过实参结构匹配推断，可用 f::<T>(x) 显式给出实参。不从 impl 反推。类型别名先透明展开，循环拒绝。
- TRAIT-01 trait Hash { fn hash(&self) -> u64 } 通过 impl Hash for Image 提供唯一实现。参数化实现仅匹配具名外层和互异的直接形参。冲突、缺方法、重复签名和特例拒绝。内置 Drop 和 Copy 同样必须显式实现，不允许重叠。普通方法优先，多个同名 Trait 需用 Hash::hash(&x) 限定。按值接收者遵循 OWN-01，点调用可自动借用接收者。普通函数与 Trait::method 仍需显式借用普通值。对已有的可写引用，重借用由特化前的形参声明决定，见 [REF-03](views.md)。
- SOLVE-01 参数目标只查当前函数 bounds。具体目标按 Trait 和外层类型索引，递归只访问严格更小的直接实参。缓存成功和失败，版本随实现表生命周期失效。保留访问标记、深度限制和失败链。缺少 Image 实现时报告 Vec<Option<Image>> 到 Image 的完整链。
- MONO-01 按定义号、类型实参和编译期值实参生成实例，方法槽在实例化时绑定。递归同实例可复用，持续扩张和过多实例拒绝。运行时实参从左到右求值一次，临时值、返回和退出按具体类型执行 M2 规则。--timings 独立统计约束查询、命中、泛型体检查、实例和 IR 字节。

## 常量泛型

类型形参写成 `T` 或 `T: Trait`，标量常量形参写成 `comptime N: usize`。两者共享声明顺序和实例缓存。调用普通函数时，字面量、外层形参和计算出的常量都通过 `::<...>` 传入，例如 `first::<i32, 2>(xs)`。数组长度也能从实参推断。见[常量求值与特化](comptime.md#参数与缓存)。

## 参数位置的 impl Trait

普通函数和固有方法可以把约束直接写在参数上，例如 `fn draw(id: impl WidgetKey, value: impl Copy + Move)`。每个 `impl` 都引入独立的匿名类型参数，调用端从实参推导，编译器沿用命名泛型的约束检查和静态分发。显式 `::<...>` 只填写命名参数。若两个参数必须同型，使用 `fn pair<T: WidgetKey>(a: T, b: T)`。闭包仍用 `impl Fn(...)` 或 `impl FnMut(...)`，普通 trait 的返回位置暂未开放。

测试见 [generics.rs](../crates/deox/tests/generics.rs)。

## 数值约束

函数可用内建约束 Number 和 Float。Number 接受所有整数和浮点数，Float 只接受 f32 和 f64。Float 蕴含 Number，Number 蕴含 Copy 和 Move。两者允许同型的比较和基本算术，不开放整数专用的位运算。数值字面量在特化时按目标类型检查范围。对于所有参数都是同一个数值类型参数的函数，已知类型的实参也能为前面的字面量提供类型信息。

[math.dx](../lib/math.dx) 用普通泛型函数提供 min、max、clamp 和 lerp。同一个 comptime fn 可以接收运行时参数，也可以在 comptime 中调用。内建操作保留绝对值、取整、平方根和位转换。[render.dx](../lib/render.dx) 使用编译期分支选择具体的数字格式化算法。
