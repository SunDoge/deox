# 字节、UTF-8 与流式读写

Deox 的文本字面量和 `str::View` 都是借用的字节切片。用 [std::str](../lib/str.dx) 解析 ASCII 分隔符，用 [std::utf8](../lib/utf8.dx) 校验外部文本并按 Unicode 标量遍历。需要拥有文本时使用 [mem::String](memory.md)。

```deox
import std::core;
import std::str;
import std::utf8;

fn main()->i32 {
    let mut rows=str::lines("  name = 你好\r\n");
    let core::Option::Some(row)=rows.next() else {return 1;};
    let core::Option::Some(pair)=str::split_once(row,"=") else {return 2;};
    if !str::eq_ignore_ascii_case(str::trim(pair.left),"NAME") {return 3;}
    let core::Result::Ok(text)=utf8::validate(str::trim(pair.right)) else {return 4;};
    let mut chars=text.chars();
    assert(core::unwrap_or(chars.next(),0)==0x4f60);
    assert(chars.position()==3);
    42
}
```

- `lines` 按 LF 和 CRLF 逐行返回借用视图。保留中间空行和单独的 CR。最后一个换行符后不追加空行。空输入直接结束。
- `strip_prefix`、`strip_suffix` 去掉匹配的前后缀，未匹配返回 None。`rfind` 返回最右边的字节下标，空模式匹配末尾。`rsplit_once` 从右侧分隔一次，空分隔符返回 None。`eq_ignore_ascii_case` 仅折叠英文字母大小写。
- `utf8::validate` 按 [RFC 3629](https://www.rfc-editor.org/rfc/rfc3629) 检查完整切片。允许零字节。失败的 `valid_up_to` 是有效前缀的字节数，`error_len` 是需要跳过的无效字节数，0 表示末尾可能缺字节。这与 [Rust Utf8Error](https://doc.rust-lang.org/std/str/struct.Utf8Error.html) 区分无效和不完整序列的方式对应。只需判断有效性可用 `utf8::is_valid`。
- 成功返回 `utf8::Text`。使用它和派生视图期间，底层存储必须保持可读且内容不变。`is_char_boundary(i)` 判断标量边界。`slice(start,end)` 按左闭右开的字节范围取子视图，越界、反序或截断标量均返回 None。`advance(start,count)` 从某个字节位置前进 count 个标量并返回可选字节位置。
- `text.chars().next()` 逐个返回 `Option<u32>`，`position()` 返回下一个标量的字节位置。一个可见字形可能含多个标量。光标与选区需由排版引擎处理。`utf8::encode(code,&mut out)` 将一个标量编码到 `[u8;4]`，返回写入长度。非法标量返回 None 且保留原缓冲区。

## 流式读写

[std::io](../lib/io.dx) 的 `Read` 和 `Write` 是静态分发的 trait。实现者为一次读取或写入返回实际传输的字节数。读取非空缓冲区时，返回 0 表示流结束。写入方还需要实现 `flush`。具体实现与失败用例见[流测试](../tests/std/streams.dx)。

- `io::read_exact(&mut input,dst)` 读满切片，提前结束返回 UnexpectedEof。`io::write_all(&mut output,src)` 持续写到结束，写入没有进展时返回 WriteZero。`io::copy(&mut input,&mut output)` 返回复制的 u64 字节数。调用者需要单独检查 flush 的结果。
- `io::read_to_end(&mut input,&mut bytes)` 追加到 `mem::Vec<u8>` 并返回新增字节数。失败时已经追加的部分仍然可用。`read_to_end_limited` 的第三个参数限制本次新增的字节数。
- `io::read_to_string(&mut input)` 返回新建的 UTF-8 字符串。连续多个短读拆开的标量会先拼接再校验，出错偏移相对于本次读取的起点。`read_to_string_limited(&mut input,limit)` 限制输入字节数，`read_to_string_limited_in(a,&mut input,limit)` 还可指定分配器。
- 上述辅助函数重试 Interrupted 并拒绝实现者返回的越界计数。到达上限后会再尝试读一个字节。正好 EOF 可以成功，多出的一个字节会被消耗并返回 TooLarge。流已经读写的部分无法回滚。对可能一直不结束的输入应在适配器中另设超时。
- 格式化输出 `print`、`println` 等仍然使用尽力写入的控制台接口，详见 [GUI 基础库](gui.md)。

运行 `pixi run std-check` 测试磁盘上的标准库。`pixi run verify` 还会通过[对照测试](../crates/deox/tests/stdlib.rs)校验全部 Unicode 标量、所有双字节组合和多字节边界。
