# std::serde

[示例](../examples/serde.dx) 使用同一个公开字段结构体在表单和 [JSON](json.md) 之间转换。

```deox
struct Search {
    pub query: mem::String,
    pub page: u32,
    pub cursor: core::Option<mem::String>
}

let core::Result::Ok(search) = form::decode::<Search>("page=3&query=Deox+%26+Rust") else {
    return 1;
};
let core::Result::Ok(text) = json::encode(&search) else {
    return 2;
};
```

输出为 `{"query":"Deox & Rust","page":3,"cursor":null}`。普通应用只需导入用到的格式模块。结构体无需额外标记，两个格式也不互相依赖。

## 字段重命名

```deox
struct User {
    #[serde(rename = "display-name")]
    pub name: mem::String,
    pub id: u32
}
```

编码和解码都使用 `display-name`。JSON、表单和流式读取共享这个名字，代码里仍写 `user.name`。原名不会作为备用输入键。属性必须放在 `pub` 前面，只接受一个字符串字面量。同一个字段重复声明 `rename` 时，解析器报告 E0606。两个字段最终名称相同时，首次为该类型生成序列化或反序列化代码时报告 E0606。字段可见性规则不变。

Serde 通过 [通用字段属性](comptime.md#自定义字段属性) 查询 `#unique(#attr(f, "serde", "rename", f.name))`。其他命名空间的属性可以与它共存。当前 Serde 仅消费 `rename`，其他键不会改变映射。

## 表单和查询参数

`std::encoding::form` 处理 `application/x-www-form-urlencoded` 的键值部分。传入 URL 查询时去掉开头的问号和末尾的片段。与 JSON 一样，`encode(&value)` 和 `decode::<T>(bytes)` 都有首参数为分配器的 `encode_in` 和 `decode_in` 版本。返回的字符串和字段由调用方拥有。

- 顶层使用平铺结构体。支持字符串、有限数字、布尔和可选字段。布尔值使用小写 true 和 false。数组和嵌套对象没有约定的映射，遇到时返回 Type。
- 编码使用声明顺序。None 省略整个键值对，空字符串写出 `name=`。字段缺失只对 Option 有效。键名没有等号时，值按空字符串处理。解码时忽略未知字段，拒绝解转义后重复的键。
- 空格写成 `+`，字面加号写成 `%2B`。非 ASCII 文本按 UTF-8 字节逐个转义。非法百分号序列和无效 UTF-8 都会报错。错误包含 `code` 和从零开始的字节位置 `offset`，类型和范围错误指向值的开头。
- 当前实现先解析全部键值对并做线性查找。包含大量不同键的输入有平方级的重复检查成本。

## 添加格式

[serde.dx](../lib/serde.dx) 在 `#[specialize]` 函数里展开结构体字段、容器和可选值，并统一处理十进制数值的精度与范围。格式适配器使用公开方法，编译器按具体类型检查实际用到的方法。仅写字符串结构体的适配器可以只实现四个方法，见 [Counter 测试](../tests/std/serde.dx)。

**序列化** 调用 `serde::serialize::<S, T, E>(&mut writer, &value)`，返回 `core::Result<(), E>`。除 `range_error` 外，写入方法接收 `&mut self` 并返回该结果。

| 数据 | S 的方法 |
| --- | --- |
| 标量 | `boolean(bool)`、`string(&[u8])`、`number(&[u8])`、`write_null()` |
| 浮点数非有限 | `range_error(&self) -> E` |
| 对象 | `begin_object()`、每个值前的 `field(i32, &[u8])`、`end_object()` |
| 数组 | `begin_array()`、每个值前的 `element(usize)`、`end_array()` |

索引从零开始，字段名是静态字节串。数字是临时十进制字节串，必须在方法返回前消费或复制。

**反序列化** 调用 `serde::deserialize::<D, T, E>(allocator, &doc)`，返回 `core::Result<T, E>`。根节点编号为 0。已有 `json::Value` 时可直接作为 D 使用，避免重复解析。以下方法都接收 `&self`，表中的 i 为 usize。

| 数据 | D 的方法 |
| --- | --- |
| 缺失和空值 | `missing(i) -> bool`、`is_null(i) -> bool` |
| 标量 | `boolean(i) -> Result<bool,E>`、`string(i)` 和 `number(i)` 返回 `Result<&[u8],E>` |
| 对象 | `object(i) -> Result<(),E>` 校验类型，`member(i, name: &[u8]) -> usize` 返回子节点或缺失标记 |
| 数组 | `array(i) -> Result<usize,E>` 返回首元素，`end(i) -> usize` 跳过整棵子树。空数组首元素等于结束位置 |
| 错误 | `missing_error(parent)`、`range_error(i)`、`alloc_error(i)` 返回 E |

E 必须满足 Copy，解码目标必须满足 Move。当前接口面向文本格式和可按编号访问的文档。暂未提供二进制数值事件。

## 流式适配器

使用 [JSON 记录流](json.md#逐条读取) 时直接调用 `stream::next`。新格式可用 `serde::deserialize_next::<S, D, T, E, F>(&mut source)` 复用类型映射。S 是记录流，D 是单条文档，T 是目标类型，E 和 F 分别是流错误和文档错误，两者都需要满足 Copy。

- `pull(&mut self) -> core::Result<core::Option<D>, E>` 每次仅取一份文档，结束时返回 None。
- `allocator(&self) -> mem::Allocator` 提供目标字符串和容器的分配器。
- `fail(&mut self, error: F) -> E` 把类型转换错误映射到流中的位置，并更新流状态。

每次调用返回 `core::Result<core::Option<T>, E>`。本次的临时文档随调用结束释放，已返回的值可以跨多次读取持有。
