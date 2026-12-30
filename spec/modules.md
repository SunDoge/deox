# 模块、包与对外接口

一个文件就是一个模块。导入只在当前文件生效，默认使用路径末段为模块名，`as` 指定别名。用换行或分号结束导入。所有跨文件顶层引用都写模块名，不支持通配符和选择性导入。

```deox
// src/pages/home.dx
fn offset() -> i32 { 2 }
pub fn render() -> i32 { 40 + offset() }
```

```deox
// src/main.dx
import app.pages.home as page
import std.core

fn main() -> i32 {
    core.unwrap_or(core.Option::Some(page.render()), 0)
}
```

## 路径与依赖

- `app` 指向当前包。沿入口文件的父目录向上查找最近的 `deox.toml`。有清单时，源码根为清单旁的 `src/` 目录，若该目录不存在则使用清单所在目录。无清单时使用入口文件所在目录。
- `std` 固定指向编译器内置的 core、memory、collections、stack、arena、persist。本地同名文件不会覆盖它。
- 其他首段来自当前包清单的直接依赖。只支持本地路径，路径相对于声明它的清单。依赖包也需要自己的清单，可以为空。在依赖包内，`app` 指向该依赖自身。

```toml
[dependencies]
plico = { path = "../plico" }
```

`import plico` 加载依赖源码根的 `lib.dx`，`import plico.ui` 加载 `ui.dx`。同一文件只加载一次。已加载模块形成有向无环图，环路报 E0505 并显示路径。页面间需要共享状态时，可以把状态类型提取到独立模块。详见[按需加载](demand.md)。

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

- ENUM-01 enum Option<T> { None, Some(T) } 的变体带零或一个值。构造 Option::Some(x)，无从推断时写 Option::None::<i32>()。变体不允许普通字段访问。标记与各负载槽组成布局，仅活动变体拥有负载，未选中的负载不析构。
- MATCH-01 match e { Some(x) => x, None => 0 } 按值求值一次，分支必须覆盖全部变体且不重复。只执行选中分支，正常分支同型，提前退出按 M2 清理。初版仅允许绑定 Copy 负载，非 Copy 负载允许 _ 忽略或 ref 借用。绑定限当前分支使用。
- FFI-01 使用 extern fn 导入主机符号，#[export] fn 导出 C ABI 函数。共享记录使用 #[repr(C)]。详见 [Rust 双向调用与类型契约](ffi.md)。
- LIB-01 库使用显式模块加载。固定容量存储不重新分配，超限 trap。Arena 节点只在存储存活且未移动时可引用。测试使用带跨节点引用的分词样例。

测试见 tests/modules.rs。
