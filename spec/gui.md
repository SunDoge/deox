# GUI 业务代码的基础 API

要打开实际桌面窗口，见 [Plico 计数器、热重载和发布](plico.md)。本页末尾的单帧基准只测独立的业务程序。

## 数值和数学

导入 `std::math` 即可使用下列函数。常量调用可放入 `comptime { ... }`。参数须同型，无后缀字面量可从参数或返回值推断宽度。具体的[数值转换规则](syntax.md)也适用于 FFI 数据。

| 调用 | 类型和行为 |
| --- | --- |
| `math::min(x, y)`、`math::max(x, y)` | 所有数字。一个参数为 NaN 时返回另一个，相等时返回第一个。 |
| `math::clamp(x, lo, hi)` | 所有数字。要求 `lo <= hi`，否则编译期求值失败或运行时陷阱。NaN 输入原样返回。 |
| `math::abs(x)` | 所有数字。有符号最小值按补码回绕到自身。 |
| `math::floor(x)`、`math::ceil(x)`、`math::trunc(x)` | 保持浮点类型，分别向下、向上、向零取整。 |
| `math::round(x)` | 最近整数，正好居中时远离零。 |
| `math::lerp(a, b, t)` | 浮点插值。t 为 0 或 1 时直接返回端点，异号时使用加权和以免端点之差溢出。允许外推。 |
| `math::sqrt(x)`、`math::is_nan(x)`、`math::is_finite(x)` | 平方根、NaN 判断、有限值判断。 |
| `math::to_bits(x)`、`math::from_bits(bits)` | f32 和 u32 或 f64 和 u64 按位互转，包括负零与 NaN 的载荷。 |

```deox
import std::math;

fn position(t: f32) -> f32 {
    math::round(math::lerp(8, 320, math::clamp(t, 0, 1)))
}
```

参考[数学测试](../tests/run/math.dx)、[调试状态快照](demand.md)和[跨语言 Viewport 示例](../examples/ffi/math.dx)。

## 终端输出、日志和文本构造

```deox
import std::io;
import std::fmt;
import std::log;
import std::memory as mem;

fn main() -> i32 {
    let mut title = fmt::format_in(mem::allocator(), "Count: {}", 42);
    fmt::write(&mut title, "  FPS: {:.2}", 59.875f32);
    io::println("{}", title);
    log::debug("bytes: {}", title.len());
    0
}
```

- `io::print`、`io::println` 写 stdout，`io::eprint`、`io::eprintln` 写 stderr。带 ln 的函数追加换行，单独调用 `io::println()` 输出空行。
- `log::debug`、`log::info`、`log::warn`、`log::error` 带级别前缀和换行，写 stderr。release 会移除 debug 调用及其参数求值，业务副作用应放在调用外。
- `fmt::format("…", ...)` 返回拥有所有权的 UTF-8 `mem::String`。`fmt::format_in(a, "…", ...)` 接收显式分配器。`fmt::write(&mut s, "…", ...)` 追加到已有字符串。如果追加中的后续字段可能借用了旧缓冲区，先用同一分配器暂存，避免扩容导致输入失效。UTF-8 校验或分配失败沿用 String 的陷阱行为。
- 模板须为字面量。动态内容写 `io::println("{}", input)`。每个占位符按顺序取一个参数，从左向右各求值一次。借用 String 不会移走所有权。使用 `{{` 和 `}}` 表示花括号，百分号与内嵌零字节按原样输出。模板错误报 E1301，参数类型不匹配报 E1302。

| 格式 | 行为 |
| --- | --- |
| `{}` | 整数十进制、bool、浮点、`&[u8]`、String 或相应共享引用。f32、f64 默认分别保留最多 7、15 位有效数字，去尾零，极小或极大值切换到科学计数法。 |
| `{:.N}` | 浮点定点格式，N 取 0 至 18。对实际二进制值做一次最近偶数舍入，保留负零。 |
| `{:x}`、`{:X}`、`{:b}`、`{:o}` | 小写或大写十六进制、二进制、八进制。负数用负号加绝对值。 |

模板在编译期拆成普通调用。整数和十进制算法见 [render.dx](../lib/render.dx)，短行合并、长行分块和短写重试见 [io.dx](../lib/io.dx)。直接打印使用栈缓冲，单个字面量跳过缓冲。写入失败时停止该段输出，当前 API 不返回错误，也不保证多个线程输出整行原子性。WASI 使用标准输出，浏览器和 Node 的绑定允许提供 `dx_web_write(fd, bytes)` 接收各段字节。浏览器默认回退到 console，要求精确字节流时请提供回调。

### 自定义带格式的输出

[io.dx](../lib/io.dx) 中的 println 和 eprintln 以及 [log.dx](../lib/log.dx) 的日志级别都是 Deox 函数。应用也可以用相同的 `#[format]` 标记包装一个输出操作。

```deox
import std::io;

#[format]
fn event(text: &[u8]) { io::println("[event] {}", text) }

fn main() -> i32 {
    event("clicked {} times", 42);
    0
}
```

声明必须是顶层、非泛型、单个 `&[u8]` 参数且返回单元。函数体只能将参数作为唯一一个 `{}` 传给 io::print、io::eprint 或已经声明的流转发函数。调用处的模板在编译时与外层前后缀拼接，不生成独立函数或临时 String。空函数体表示禁用，仍检查模板语法和参数个数，跳过参数的类型检查和求值。配合顶层 `comptime if build::debug` 与空的 else 版本，就能像 log::debug 一样在发布构建中移除调用。无效的转发声明报 E1303。

## 字符串视图和输入解析

```deox
import std::str;
import std::core;

fn parse_width(input: str::View) -> core::Option<f32> {
    let core::Option::Some(pair) = str::split_once(input, "=") else { return core::Option::None(); };
    if !str::eq(str::trim(pair.left), "width") { return core::Option::None(); }
    str::parse_f32(str::trim(pair.right))
}
```

`str::View` 是 `&[u8]` 的别名。`str::view(&owned)` 和 `owned.as_bytes()` 都借用现有 String。字面量可直接作为视图。所有偏移和长度以字节计，比较按字节顺序进行。修改或销毁缓冲区前应停止使用旧视图。

- `eq`、`compare`、`starts_with`、`ends_with` 和 `contains` 用于比较和匹配。compare 返回 -1、0 或 1。`find(s, needle)` 返回 `Option<usize>`，空 needle 匹配位置 0。
- `trim_start`、`trim_end` 和 `trim` 去掉 ASCII 空白。`split_once(s, sep)` 返回 `Option<Pair>`，包含 left 和 right。`let mut fields = str::split(s, sep)` 后可用 `fields.next()` 逐段获取 `Option<View>`。保留空字段，空分隔符表示不拆分。以上操作均不分配堆内存。
- `parse_i32`、`parse_i64`、`parse_u8`、`parse_u32`、`parse_u64`、`parse_usize` 接受十进制整数。支持前导加号，有符号类型还可带减号。`parse_f32`、`parse_f64` 接受带可选符号、小数点和指数的十进制数。失败和溢出返回 `None`，不会自动去空白，不接受 NaN 或 inf。下溢按目标精度舍入至次正规数或带符号零。反向转换使用 `fmt::format("{}", number)`。
- [str.dx](../lib/str.dx) 和 [decimal.dx](../lib/decimal.dx) 用 Deox 实现。快速路径的整数和十次幂均可精确表示，长输入通过固定容量的多字整数直接舍入至目标精度。用 `deox test lib/str.dx` 运行库内测试。

## 帧时间

```deox
import std::time;
import std::io;

fn main() -> i32 {
    let start = time::Instant::now();
    let budget = time::Duration::from_micros(16667);
    let elapsed = start.elapsed();
    io::println("{:.3} ms, budget {} µs", elapsed.as_secs_f64() * 1000, budget.as_micros());
    0
}
```

- `Instant::now()` 和 `time::now()` 读取同一个单调时钟，没有日期或 Unix 时间含义。`later.duration_since(earlier)` 和 `start.elapsed()` 返回 Duration。顺序颠倒时结果为零。
- `Duration::from_nanos`、`from_micros`、`from_millis`、`from_secs` 接收 u64，`from_secs_f64` 将秒数舍入至纳秒。负数、非有限值和超出 u64 纳秒的输入触发陷阱。整数 `as_nanos`、`as_micros`、`as_millis`、`as_secs` 向下取整。`as_secs_f32` 和 `as_secs_f64` 保留小数，还可用 `is_zero()` 判断零间隔。
- 在 [time.dx](../lib/time.dx) 和 [io.dx](../lib/io.dx) 中，`comptime if` 按目标裁剪 FFI 调用。函数体内的 `build::linux`、`build::windows`、`build::macos`、`build::wasm`、`build::wasi` 和 `build::web` 表示编译目标。Linux 和 macOS 使用 clock_gettime，Windows 使用性能计数器，WASI 使用单调时钟，Web 绑定使用 performance.now()。实际精度取决于平台。时钟调用失败会触发陷阱。
- [业务示例](../examples/gui.dx) 模拟一次事件更新，不依赖窗口系统。运行 `deox test lib/time.dx` 可验证本机时钟和单位换算。

## 一次业务编辑到可执行结果

运行 `pixi run gui-bench`。下表是 Linux x86-64、Core Ultra 9 285K、Pixi LLVM 23.1.7 和 Rust 1.101.0 上的进程墙钟中位数，单位为毫秒。[完整结果](gui-builds.txt) 也记录了 P95 和单函数缓存。旧版取提交 `a7f6b40`。两版 Deox 使用 release 编译器、原生 -O0、`--cache-dir` 和默认分组。Rust 对照为无外部依赖的 Cargo dev 工程，开启增量，关闭调试符号。未改动时 Cargo 可以直接跳过编译。

| 场景 | 旧 Deox 构建 | 新 Deox 构建 | Cargo 构建 | 新 Deox 构建并执行 | Cargo 构建并执行 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 空构建缓存 | 29.36 | 29.79 | 100.68 | 30.55 | 101.62 |
| 无改动 | 2.00 | 1.96 | 8.86 | 2.57 | 9.64 |
| 改标签 | 29.00 | 17.75 | 63.72 | 18.50 | 64.56 |
| 改计算 | 29.30 | 17.31 | 62.72 | 17.96 | 63.57 |

[脚本](../scripts/gui_bench.py) 从 gui.dx 提取程序，将固定断言移到脚本里。每轮用不同的文案或计数增量，只改一处，校验 stdout、调试日志和退出码。每组预热 2 轮，再轮换顺序测量 21 轮。空缓存每次新建，未清空系统页缓存。计时不含写源码、启动 Pixi、构建编译器或检查输出。构建并执行包含启动应用和退出。

这次改动把小型主模块与较重的标准库代码分组，并让每个单元只包含实际引用的字符串。空缓存增加了约 0.43 毫秒，改文案与逻辑分别节省了约 39% 和 41%。使用 `--function-cache` 时，改文案从重编 52 个函数降到 1 个。这个样例仍以默认分组最快。这里测的是单帧业务程序，未启动真实窗口或重新编译 Rust GUI 框架，数据不能外推到完整 Plico 项目。

要复测优化前后的差异，先将旧 release 编译器保存为单独的文件，在同一套 Pixi 工具链下构建当前版本，再运行以下命令。

```sh
pixi run python scripts/gui_bench.py --baseline /path/to/old/deox --rust
```
