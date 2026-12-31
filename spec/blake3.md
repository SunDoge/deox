# std::blake3

[标量实现](../lib/blake3.dx) 使用 Deox 的定宽整数、定长数组和借用切片，显式按小端序读写。不依赖 FFI、堆分配、显式 SIMD 或并行运行时。编译器自身的缓存继续使用 Rust 的 `blake3` crate。

## 接口

```deox
import std::blake3;
import std::io;

fn main()->i32 {
    let digest=blake3::hash("abc");
    let hex=blake3::to_hex(&digest);
    io::println("{}", &hex[0..64]);
    0
}
```

- `hash(bytes)` 返回 `Digest`（32 字节）。`to_hex(&digest)` 返回 64 字节小写 ASCII，不附加终止符。
- `keyed_hash(&key,bytes)` 要求 `key` 为固定的 `[u8;32]`。`derive_key(context,material)` 接收上下文和输入材料两个字节切片。
- [流式示例](../examples/blake3.dx) 使用 `Hasher::new()`。另外两种模式分别用 `Hasher::new_keyed(&key)` 和 `Hasher::new_derive_key(context)`。调用 `update(bytes)` 追加数据，`finalize()` 不消耗状态，可以继续追加。`reset()` 保留模式和密钥，重新开始计算。它不保证擦除内存。
- `finalize_xof()` 返回独立的 `OutputReader`。用 `reader.fill(&mut buf[0..n])` 连续读取，`position()` 和 `set_position(offset)` 以字节为单位。读取后的偏移需能用 u64 表示。

## 开发和复测

在仓库根目录预先编译一次驱动。修改标准库时用 `--std-dir lib` 直接加载工作树，避免每轮重新构建嵌入标准库的 Rust 编译器。

```sh
pixi run cargo build --locked --release --bin deox
pixi run target/release/deox test tests/std/blake3.dx --std-dir lib --timings
taskset -c 0-3 pixi run blake3-loop
pixi run cargo test --locked -p deox --test blake3
```

[开发循环脚本](../scripts/blake3_loop.py) 在临时目录中重复 21 轮，每轮使用独立的缓存根目录，先测试原实现，再修改 `Hasher::update` 每次复制的最大字节数，重复测试并对照禁用缓存的结果。最后故意改错十六进制字符表，检查测试能否发现错误。每次启动独立的 `deox test` 进程。计时包含编译、链接与运行 [4 个单元测试](../tests/std/blake3.dx)，不含写文件、启动 Pixi、构建驱动和 Rust 差分测试。

Linux x86-64，Core Ultra 9 285K，固定 4 核，Release 编译器生成 Debug 测试程序。单位为毫秒。

| 场景 | 中位数 | P95 |
|---|---:|---:|
| 两层编译缓存为空 | 83.97 | 102.89 |
| 编辑后，复用 30 个单元，编译 1 个 | 16.21 | 18.14 |
| 无修改重跑 | 3.50 | 4.37 |
| 编辑后禁用缓存 | 166.13 | 167.98 |

空缓存与禁用缓存的代码生成分组不同，本次分别为 31 和 2 个单元。两者耗时之差包含分组策略的影响。

[差分测试](../crates/deox/tests/blake3.rs) 在 `-O0` 和 `-O2` 下检查三种模式，每种模式核对前 131 字节和从偏移 `0x40_0000_0001` 开始的 65 字节。包含 35 组[官方向量](../tests/blake3/test_vectors.json)和 14 组可复现的二进制输入。测试向量原样取自 [BLAKE3 1.8.9](https://github.com/BLAKE3-team/BLAKE3/blob/1.8.9/test_vectors/test_vectors.json)，使用上游提供的 [CC0 许可](https://github.com/BLAKE3-team/BLAKE3/blob/1.8.9/LICENSE_CC0)。
