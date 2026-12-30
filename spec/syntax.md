# 表达式与控制流

完整程序见 [modern.dx](../examples/modern.dx)，正反例见 [modern.rs](../tests/modern.rs)。

## 调用与泛型

类型位置写 `Vec<Pixel>`，声明写 `fn id<T>(x: T) -> T`。表达式显式指定泛型实参时必须写 `::<...>`。能推断实参时可以直接写 `id(42)`。

```deox
let mut pixels: Vec<Pixel> = Vec::<Pixel>.new_in(allocator())
let n = id::<usize>(42)
let item = Box::<Pixel>.init_in(allocator()) { Pixel { red: 1, green: 2 } }
```

表达式中的 `<` 不根据空格猜测泛型调用。`both(lo<hi,hi>(lo))` 的两个实参都是比较表达式。

点调用根据方法签名自动借用接收者。调用 `&mut self` 方法需要可写位置，按值方法仍遵守移动规则。普通函数的引用参数仍需显式借用。只有声明标记了 `#[trailing]` 的函数和方法允许尾随 lambda。

函数和回调签名省略返回类型时默认返回 `()`。裸 `return` 后可接换行、分号或右花括号。返回值需从同一行开始。

## 类型上下文与更新

局部标注、返回类型、已知参数和字段类型可以为字面量、枚举和记录提供上下文。不会从后续语句倒推局部变量类型。

```deox
let red: u8 = 0xff
let p: Pixel = .{ red, green: 0b1010 }
let value: Option<Pixel> = .Some(p)
```

具名初始化也可写 `Pixel { red, green: 10 }`。同名字段省略值时取当前作用域的变量。没有期望类型的 `let x = .None` 会报错。

整数支持十进制、十六进制、八进制、二进制和下划线分组，可加 `i32`、`u8`、`u64` 或 `usize` 后缀。无上下文时默认 i32。越界字面量报错。

运算优先级从高到低为一元 `- ! ~`、`* / %`、`+ -`、`<< >>`、`&`、`^`、`|`、比较、`&&`、`||`。逻辑运算短路，比较不能连写。除数为零、有符号最小值除以或取余于 -1、移位数为负或达到位宽时，编译期求值报错，运行时触发陷阱。

可更新变量、字段、索引和解引用位置。`v[index()].red += delta()` 先定位目标并读取旧值，再求右侧，索引只执行一次。覆盖资源时新值就绪后析构旧值。不可移动对象禁止普通覆盖。

## 模式与循环

```deox
for i in 0..=2 {
    let .Some(p) = pixel(u8(i)) else { continue }
    pixels.push(p)
}
for (i, p) in (&mut pixels).enumerate() {
    if i == 0 { p.red += 1 }
}
```

`if let .Some(x) = value { ... }` 在成功分支绑定载荷，可接 else。`let .Some(x) = value else { return }` 的失败分支必须退出当前执行路径。两者支持单层枚举模式。

`..` 排除上界，`..=` 包含上界，切片也支持闭区间。整数循环起止值各求值一次，闭区间允许终点为类型最大值。

数组、切片和 Vec 支持 `&` 共享遍历和 `&mut` 可写遍历。集合的 `.enumerate()` 产生从零开始的 usize 下标。数组和切片按值读取要求元素可复制。按值遍历 Vec 消费容器，先原地反转一次，再从尾部逐个移出，保持原始访问顺序。提前退出时析构剩余元素。当前 for 直接处理这些内置类型，尚无自定义迭代器协议。
