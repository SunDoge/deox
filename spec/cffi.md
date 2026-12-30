# C 与系统 API

Deox 没有 `null` 字面量。普通值、引用和裸指针都不能赋空。C 的可空指针写成 `core::Option<*const T>` 或 `core::Option<*mut T>`，使用 `match`、`if let`、`let … else` 或 `?` 取出值。

```deox
import std::core;
import std::ffi;
import std::io;

extern "C" {
    fn getenv(key:*const u8) -> core::Option<*const u8>;
    fn strlen(s:*const u8) -> usize;
}

fn main() -> i32 {
    let core::Option::Some(ptr) = getenv(c"HOME") else { return 1; };
    let home = ffi::from_raw_parts(ptr, strlen(ptr));
    io::println("{}", home);
    0
}
```

示例只在环境变量的存储仍有效时借用字节。需要长期保留时，用 `std::memory` 的 `string` 复制内容。调用 C 时仍须遵守库的并发和生命周期约定。

## 地址与空值

| Deox | 传给 C 的内容 |
| --- | --- |
| `&T`、`&mut T` | 一个指向已初始化对象的非空借用地址 |
| `&[T]`、`&mut [T]` | 数据地址和 `size_t` 元素数两个参数 |
| `*const T`、`*mut T` | 一个非空地址，可复制，不携带借用或所有权 |
| `*const ()`、`*mut ()` | 非空的 `const void *` 和 `void *` |
| `core::Option<*mut T>` | 一个可空的 `T *`，只读版本同理 |
| `extern "C" fn(i32) -> i32` | 一个非空的 `int (*)(int)`，支持用 `core::Option` 表示可空 |
| `&mut core::Option<*mut T>` | 指向可空指针槽的非空 `T **`，适用于输出参数 |

标准库 `Option` 包裹数据指针或 C 函数指针时采用这个单字表示。函数参数、返回值、数组、`#[repr(C)]` 记录和 `size_of` 共用相同布局。传入 C 的空地址写 `core::Option::None()`，非空分支写 `core::Option::Some(ptr)`。其他枚举仍使用显式标签。Windows 等平台的特殊失败值可能是非零地址，按对应接口检查。

编译器在 C 导入的返回处和导出入口检查非空声明。C 违反契约时，即使在 Release 下也会触发陷阱。由指针构造借用时还会检查对齐，构造切片时检查总字节数不超过目标的 `isize::MAX`。这些检查无法证明地址仍有效、可读写或实际分配了足够的字节。调用方负责生命周期、别名和边界，不得在缓冲区扩容或释放后继续使用旧地址。

| `import std::ffi;` 后的操作 | 用途 |
| --- | --- |
| `ffi::as_ptr(view)` | 取引用或切片的数据地址，也能把可写指针转为只读 |
| `ffi::as_mut_ptr(view)` | 从可写引用或可写切片取数据地址 |
| `ffi::cast::<U>(ptr)` | 改变目标类型，保留可写性，不能把只读指针转为可写 |
| `ffi::offset(ptr, n)` | 按目标元素个数偏移，`n` 是 `isize`，由调用方保证范围 |
| `ffi::addr(ptr)` | 返回目标的 `usize` 地址值 |
| `ffi::from_raw_parts(ptr, n)` | 用元素数构造只读切片 |
| `ffi::from_raw_parts_mut(ptr, n)` | 从可写地址构造独占切片 |

用 `*p` 读取可复制的值，`*p = v` 写入可写指针，`(*p).field` 访问字段。`&*p` 和 `&mut *p` 显式建立借用。禁止解引用无类型地址或不透明句柄。

## 字符串和类型

`c"hello"` 的类型是 `*const u8`。编译器在 UTF-8 字节末尾添加一个零，不分配堆内存，拒绝内部的零字节。`"hello"` 仍是带长度的 `&[u8]`。动态数据使用 `ffi::CString::new(bytes)` 或 `ffi::CString::new_in(allocator, bytes)`。结果为 `core::Result<ffi::CString, ffi::CStringError>`。内部零字节返回 `InteriorNul(index)`，分配失败返回 `Allocation`。在持有对象期间使用 `.as_ptr()`，`.as_bytes()` 不含末尾零，`.as_bytes_with_nul()` 包含末尾零。

`ffi::c_str(ptr, limit)` 最多扫描 `limit` 个字节，在范围内找到终止零时返回 `core::Option::Some(view)`，否则返回 `None`。调用方须保证首个终止零或上限之前的字节可读，结果借用原存储。

标准库提供 `c_void`、`c_char`、`c_schar`、`c_uchar`、`c_short`、`c_ushort`、`c_int`、`c_uint`、`c_long`、`c_ulong`、`c_longlong`、`c_ulonglong`、`c_float`、`c_double`、`wchar_t`、`size_t`、`ssize_t`、`ptrdiff_t`。按编译目标选择宽度和符号，例如 64 位 Windows 的 `c_long` 是 `i32`。字符串指针使用字节视图，单个按值传入的 C `char` 使用 `ffi::c_char`。

数值别名可以直接做显式转换，例如 `ffi::c_ulong(bytes.len())`。窄化前先按目标检查范围。

## 函数指针

原生目标支持固定签名的 `extern "C" fn`。签名可包含具体标量、数据指针、函数指针和对应的可空指针，也可以返回 `()`。用无捕获闭包、已声明的 C 函数或 `#[export]` 函数创建函数指针。回调只占一个地址，C 端可以在所属代码仍加载时调用该地址。

```deox
import std::core;

type Operation = extern "C" fn(i32) -> i32;
extern "C" fn select_operation(kind:i32) -> core::Option<Operation>;

fn apply(kind:i32, x:i32) -> core::Option<i32> {
    let op = select_operation(kind)?;
    core::Option::Some(op(x))
}

fn increment() -> Operation {
    [] |x| { x+1 }
}
```

参见 [qsort 与 bsearch 示例](../examples/cffi/sort.dx)。在 C 函数指针上下文里写 `[] |a, b| { ... }`，参数类型从签名推导。编译器拒绝捕获局部变量。需要携带环境并由宿主同步调用时，可以使用 [impl Fn 与 impl FnMut](ffi.md#调用期间的闭包)。间接调用的非空参数与结果也受 C 边界检查。签名、线程、地址有效期以及是否允许重入仍由两端约定。

## 从 C 头文件生成绑定

在仓库根目录进入 `pixi shell`，运行下面的命令即可编译[单调时钟示例](../examples/cffi/clock.dx)。

```sh
cargo build --workspace
mkdir -p target/clock-demo/app/src
target/debug/deox-bindgen --header time.h --function clock_gettime \
  --record timespec --constant CLOCK_MONOTONIC -o target/clock-demo/clock
printf '[dependencies]\nclock = { path = "../clock" }\n' > target/clock-demo/app/deox.toml
cp examples/cffi/clock.dx target/clock-demo/app/src/main.dx
target/debug/deox build target/clock-demo/app/src/main.dx -o target/clock-demo/now
target/clock-demo/now
```

`deox-bindgen` 在生成时调用 Clang 解析 C17 声明和常量表达式。交叉生成无需运行目标程序。产物包括可读的 `src/lib.dx`、带目标的 `deox.toml` 和记录符号、字段偏移、大小、对齐等信息的 `abi.json`。生成器用 Deox 的编译期求值检查布局，失败时不写入包。日常编译可以直接导入这个包。传入 `--check` 可以检查绑定是否过期。重新生成会保留内容相同的文件及修改时间。

| 选项 | 行为 |
| --- | --- |
| `--function f,g` | 选择固定参数的 C 函数。未展开的结构体指针保留为不透明句柄。 |
| `--record Name` | 展开有完整定义的结构体或别名，生成 `#[repr(C)]`、公开字段和 `Copy`。内嵌记录也需选择。 |
| `--constant A,B` | 选取整型宏或枚举常量，生成为无参数的 `comptime fn`，用 `clock::CLOCK_MONOTONIC()` 调用。 |
| `--nullable-arg f:2` | 允许对未标注的第二个指针参数传 `None`。编号从 1 开始。 |
| `--nonnull-return f` | 根据库的契约，把未标注的指针结果声明为非空。 |
| `-I DIR`、`-D NAME=VALUE` | 传入头文件搜索目录和预处理宏。选择项、路径和宏都可重复。 |
| `--target TARGET`、`--sysroot DIR`、`--clang PATH` | 使用与目标库一致的架构、SDK 和 Clang。不同编译目标使用独立的输出目录。 |

生成器逐层保留 `const`、`_Nonnull` 和 `_Nullable`。指针返回值、结构体指针字段和指针槽默认可空。直接传给 C 的指针实参默认要求非空。显式标注优先，互相矛盾的命令行覆盖会报错。未标注的契约仍需对照库文档核实。保留字改名时会用 `#[link_name]` 保留链接符号。

例如 [SQLite 示例](../examples/cffi/sqlite.dx) 的 `sqlite3_open` 接收一个 `sqlite3 **` 输出参数。生成的签名要求槽位地址非空，槽位里的句柄可以为空。

```deox
let mut conn:core::Option<*mut sql::sqlite3> = core::Option::None();
let status = sql::sqlite3_open(c":memory:", ffi::as_mut_ptr(&mut conn));
let db = Database(conn?);
```

示例在检查状态码前就接管返回的非空句柄，失败分支同样能关闭数据库。调用 `sqlite3_prepare_v2` 时允许忽略 SQL 尾部地址，因此生成时指定 `--nullable-arg sqlite3_prepare_v2:5`。完整生成、链接和运行命令见 [cffi-check.sh](../scripts/cffi-check.sh)。在 Pixi 环境中可直接运行 `pixi run cffi-check`。

## 声明和链接

```deox
extern "C" {
    pub type File;
    #[link_name("tmpfile")]
    pub fn open() -> core::Option<*mut File>;
    pub fn fclose(file:*mut File) -> i32;
}
```

`type File;` 声明没有公开布局的 C 类型，只能作为指针目标。不同类型的句柄不会隐式互换。`pub` 对同包其他模块开放，`#[link_name("…")]` 指定原始 C 符号名。编译器按模块解析本地名字，同一 C 符号的底层参数和返回类型必须一致。完整的 [文件读写示例](../examples/cffi/file.dx) 用 `Drop` 保证正常返回和提前返回时关闭文件。

```sh
pixi run build
pixi run target/debug/deox build examples/cffi/file.dx -o target/file-example
target/file-example
```

`deox build` 和 `deox test` 接受重复的 `-L DIR` / `--lib-dir DIR`、`--link FILE`、`-l NAME` / `--lib NAME`。驱动先传搜索路径，再传显式文件，最后按指定顺序传库名。macOS 目标还可传 `-F DIR` / `--framework-dir DIR` 和 `--framework Foundation`，系统框架需要目标 SDK。交叉链接使用目标库。显式链接选项会保留目标文件缓存，每次重新链接以反映外部变化。生成对象文件或静态库时，由最终可执行文件的构建方负责链接依赖。

当前使用固定参数 C 调用约定。记录通过指针或引用传递。变参、按值传递记录、位域和联合体可用薄 C 适配层转换为上述接口。Rust SDK 的环境指针和闭包回调约定见 [双向调用](ffi.md)。
