# std::encoding::json

[完整示例](../examples/json.dx) 通过 `import std::encoding::json;` 引入。标准库用 Deox 实现 JSON 语法、数值转换和字段映射。编译器只展开通用的字段操作。

```deox
struct User { pub id: u64, pub name: mem::String }

let core::Result::Ok(user) = json::decode::<User>(src) else { return 1; };
let core::Result::Ok(text) = json::encode(&user) else { return 2; };
```

- 支持布尔值、内建整数、有限的 f32 和 f64、`mem::String`、`mem::Vec<T>`、`core::Option<T>` 及其嵌套和公开字段结构体。解码结果拥有自己的字符串和容器。编码只借用输入。
- 对象按名字解码，忽略未知字段，拒绝重复键。字段缺失或值为 null 时，Option 得到 None。其他字段缺失报 Missing，null 报 Type。编码按声明顺序输出，None 写成 null。整数只接受整数字面量，越界报 Range。
- `parse(src)` 返回拥有数据的 `Value`。根节点编号为 0。`v.get(0, "name")` 和 `v.at(0, 2)` 返回可选的节点编号。用该文档的有效编号调用 `kind`、`text`、`offset` 和 `end`。字符串已解转义，数字保留原文，`end` 是跳过整个子树后的编号。`stringify(&v)` 输出紧凑 JSON。
- 四个入口均返回 `core::Result`，都有首参数为 `mem::Allocator` 的 `_in` 版本。解码错误包含 `code` 和从零开始的字节偏移 `offset`，缺字段时指向外层对象开头。编码错误指向当前输出位置。
- 输入必须为 UTF-8，最多嵌套 128 层容器。当前类型化解码先解析整份文档，再构造目标值。对象键线性查找，宽对象的重复键检查最坏为平方时间。类型映射由 [std::serde](serde.md) 提供。暂无流式解码、字段重命名和自定义枚举映射。

运行 `deox test tests/std/json.dx --std-dir lib` 可验证往返、错误位置、分配失败和数值范围。
