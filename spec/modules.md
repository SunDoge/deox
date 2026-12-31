# 模块、包与对外接口

一个文件就是一个模块。导入只在当前文件生效，默认使用路径末段为模块名，`as` 指定别名。每条导入都必须以 `;` 结束，包括文件末尾的导入。所有跨文件顶层引用都写模块名，不支持通配符和选择性导入。

```deox
// src/pages/home.dx
fn offset() -> i32 { 2 }
pub fn render() -> i32 { 40 + offset() }
```

```deox
// src/main.dx
import app::pages::home as page;
import std::core;

fn main() -> i32 {
    core::unwrap_or(core::Option::Some(page::render()), 0)
}
```

## 路径与依赖

- `app` 指向当前包。沿入口文件的父目录向上查找最近的 `deox.toml`。有清单时，源码根为清单旁的 `src/` 目录，若该目录不存在则使用清单所在目录。无清单时使用入口文件所在目录。
- `std` 默认指向编译器打包的标准库，也可以[通过 Git 锁定](packages.md#用-git-锁定标准库)或显式指定开发目录。
- 其他首段来自当前包清单的直接依赖。本地路径相对于声明它的清单，也可以指定 [Git 仓库和版本](packages.md)。依赖包需要自己的清单，可以为空。在依赖包内，`app` 指向该依赖自身。

```toml
[dependencies]
plico = { path = "../plico" }
```

`import plico;` 加载依赖源码根的 `lib.dx`，`import plico::ui;` 加载 `ui.dx`。同一文件只加载一次。已加载模块形成有向无环图，环路报 E0505 并显示路径。页面间需要共享状态时，可以把状态类型提取到独立模块。详见[按需加载](demand.md)。

每个依赖只选 `path`、`git`、`header` 中的一种来源。[C 头文件依赖](cffi.md) 对应单个模块，使用 `import clock;` 或 `import clock as c;`。同一个包的多个模块可共享同一份声明和不透明类型。不同包通过包装模块共享句柄时，应由一个包集中导入相关的头文件。

## 用 Deox 开发标准库

`lib/` 中的 `.dx` 文件就是标准模块。普通构建自动把它们打包为编译器内置快照。新增 `lib/layout.dx` 即可用 `import std::layout;`，无需在 Rust 中注册模块名。子目录映射为嵌套模块，例如 `lib/encoding/hex.dx` 对应 `import std::encoding::hex;`。包内的同名文件不会隐式覆盖标准库。

[标准库依赖测试](../crates/deox-compiler/src/std_layers.rs) 按 Core、Alloc、System、Protocol 四层检查所有声明的导入，包括未使用的导入和格式化辅助模块。每层只可引用本层或更低层，整个依赖图必须无环。新增模块时请在测试中指定层级。层级只约束模块依赖，不会证明函数没有分配或系统调用。

在开发时为 `build`、`check` 或 `test` 指定 `--std-dir lib`，可用已有编译器直接试验新 API、修改实现和运行单元测试。改动语言或编译器内建操作时仍需重新构建编译器。示例命令从仓库根目录执行。

```sh
pixi run build
pixi run std-check
pixi run target/debug/deox check examples/gui.dx --std-dir lib --all --strict --borrow
pixi run target/debug/deox test tests/stdlib.dx --std-dir lib --sanitize all
pixi run target/debug/deox build examples/gui.dx --std-dir lib --cache-dir target/std-cache -o target/gui
```

`std-check` 复用已有的 target/debug/deox，找不到时才构建，也可以通过 DEOX 选择另一份编译器。它运行库内单元测试和[跨模块测试](../tests/stdlib.dx)，检查打印、GUI 与异步示例，并执行单帧更新。平时修改库代码后只需重复运行这条命令。

- 路径指向完整的、可信的标准库目录。解析 `std::name` 时只读取其中的 `name.dx`。文件缺失报 E0505，目录外的符号链接和标准库反向依赖应用报 E0508。不会自动混入其他版本的内置模块。
- 普通按需构建只加载实际使用的模块及其依赖。被加载文件的路径、内容、归属和导入关系参与缓存键。上层业务文件没改时，修改其标准库依赖也会重新检查和构建。
- 编译器提供数值与内存原语、编译期求值、格式模板展开、协程状态机和 ABI。数学组合、数字与文本转换、日志策略、流缓冲、时钟和请求生命周期在 Deox 模块中实现。平台调用、LLVM 后端和对接 Rust Future 的适配器仍依赖宿主。当前工作流可以独立迭代标准库，编译器本身仍用 Rust 构建。

## 可见性与 ABI

|声明|当前文件|其他 Deox 文件|C / Wasm 导出|
|---|---|---|---|
|`fn f()`|是|否|否|
|`pub fn f()`|是|是|否|
|`#[export] fn f()`|是|否|是|
|`#[export] pub fn f()`|是|是|是|

导出函数使用原始链接名，整个目标内必须唯一。普通 `pub` 函数仍可按需裁剪。以上规则针对已加载的文件，宿主入口建议写在构建入口文件中。

类型、字段和固有方法也默认文件私有。跨文件直接构造记录要求所有字段公开，可通过公开工厂函数封装私有字段。公开枚举的变体随类型可用。重复别名或未知成员报 E0506，访问私有成员报 E0507，清单和包归属错误报 E0508。Trait 实现要求 Trait 或最外层类型来自当前包，冲突实现报错。

## 枚举和库

- ENUM-01 enum Option<T> { None, Some(T) } 的变体带零或一个值。构造 Option::Some(x)，无从推断时写 Option::<i32>::None()。变体不允许普通字段访问。一般枚举由标记与各负载槽组成，仅活动变体拥有负载，未选中的负载不析构。标准库的 [可空指针](cffi.md#地址与空值) 用零地址表示 None。
- MATCH-01 match e { core::Option::Some(x) => x, core::Option::None => 0 } 按值求值一次，分支必须覆盖全部变体且不重复。只执行选中分支，正常分支同型，提前退出按 M2 清理。按值匹配时可以移动非 Copy 负载，前提是负载可移动且外层枚举没有自定义析构钩子。也可以用 _ 忽略或 ref 借用。绑定限当前分支使用。
- MATCH-02 `e is E::A` 和 `e is (E::A | E::B(_))` 共享借用左侧，求值一次并返回布尔值。允许匹配部分变体，禁止重复模式和变量绑定。详见[模式与循环](syntax.md#模式与循环)。
- FFI-01 使用 extern fn 导入主机符号，#[export] fn 导出 C ABI 函数。共享记录使用 #[repr(C)]。详见 [Rust 双向调用与类型契约](ffi.md)。从 C 头文件生成的依赖包在 `deox.toml` 的 `[abi]` 表中指定 `target`。导入目标不匹配的包报 E0508。
- LIB-01 库使用显式模块加载。固定容量存储不重新分配，超限 trap。Arena 节点只在存储存活且未移动时可引用。测试使用带跨节点引用的分词样例。

测试见 crates/deox/tests/modules.rs。
