# GUI 业务代码的基础 API

## 数值和数学

导入 `std.math` 即可使用下列函数。常量调用可放入 `comptime(...)`。参数须同型，无后缀字面量可从参数或返回值推断宽度。具体的[数值转换规则](syntax.md)也适用于 FFI 数据。

| 调用 | 类型和行为 |
| --- | --- |
| `math.min(x, y)`、`math.max(x, y)` | 所有数字。一个参数为 NaN 时返回另一个，相等时返回第一个。 |
| `math.clamp(x, lo, hi)` | 所有数字。要求 `lo <= hi`，否则编译期求值失败或运行时陷阱。NaN 输入原样返回。 |
| `math.abs(x)` | 所有数字。有符号最小值按补码回绕到自身。 |
| `math.floor(x)`、`math.ceil(x)`、`math.trunc(x)` | 保持浮点类型，分别向下、向上、向零取整。 |
| `math.round(x)` | 最近整数，正好居中时远离零。 |
| `math.lerp(a, b, t)` | 浮点插值 `a + (b - a) * t`，`t == 1` 时直接取 b。允许外推。 |
| `math.sqrt(x)`、`math.is_nan(x)`、`math.is_finite(x)` | 平方根、NaN 判断、有限值判断。 |
| `math.to_bits(x)`、`math.from_bits(bits)` | f32 和 u32 或 f64 和 u64 按位互转，包括负零与 NaN 的载荷。 |

```deox
import std.math;

fn position(t: f32) -> f32 {
    math.round(math.lerp(8, 320, math.clamp(t, 0, 1)))
}
```

参考[数学测试](../tests/run/math.dx)、[调试状态快照](demand.md)和[跨语言 Viewport 示例](../examples/ffi/math.dx)。
