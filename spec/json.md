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
- 输入必须为 UTF-8，最多嵌套 128 层容器。切片入口 `decode` 先解析整份文档，再构造目标值。对象键线性查找，宽对象的重复键检查最坏为平方时间。类型映射由 [std::serde](serde.md) 提供。字段名可用 `#[serde(rename = "key")]` 指定。暂不支持自定义枚举映射。

运行 `deox test tests/std/json.dx --std-dir lib` 可验证往返、错误位置、分配失败和数值范围。

## 逐条读取

[示例](../examples/json_stream.dx) 从 [NDJSON 文件](../examples/users.ndjson) 读取带重命名字段的记录。导入 `std::encoding::json_stream as stream`，将任意 `io::Read` 实现交给读取器。只使用普通 JSON 入口时无需引入 I/O 模块。

```deox
let mut users = stream::array(&mut input, 65536);
while true {
    let core::Result::Ok(item) = stream::next::<User, fs::File>(&mut users) else {
        return 2;
    };
    let core::Option::Some(user) = item else { break; };
    io::println("{} {}", user.id, user.name.as_bytes());
}
```

- `array` 依次读取顶层数组中的元素。`values` 读取由 JSON 空白分隔的独立值，适用于 NDJSON，也允许单条记录跨行。两者的 `_in` 版本在第一个参数接受分配器。
- 第二个参数是单条记录的原始字节上限，包含记录内的空白和转义，不包含外围分隔符。示例的上限为 65536 字节。读取器使用 256 字节预读缓冲和可复用的记录缓冲。每条记录先解析为一份文档，再映射到目标类型。它不会缓存整个输入，单个巨大对象仍需完整缓冲。上限不包含解析和构造目标值时的额外内存。
- `users.pull()` 可直接获取 `json::Value`。类型化入口返回 `Ok(Some(value))`，流结束时返回 `Ok(None)`。要验证最后的分隔符、数组闭合和尾部输入，必须读到 None。数组模式会等待输入结束来确认没有多余内容。提前丢弃读取器会丢弃已预读的剩余字节。
- 错误的 `offset` 是相对整个输入、从零开始的字节位置。通过 `cause` 区分 `Input(io::Error)`、`Json(json::Code)`、`TooLarge`。中断会自动重试。其他错误会终止流，后续读取返回 None。
