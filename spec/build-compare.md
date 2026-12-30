# Debug 构建、链接与增量编译

在同一台 Linux x86-64 机器上对比提交 `a96dc9b`、本次修改和 rustc 1.101.0。两版 Deox 用同一个 Pixi LLVM 23.1.7 环境构建。新版本使用批量 LLVM 工具和本机 Wild 0.10.0。旧版本使用 Clang 和 Pixi GNU ld。完整数据、CPU 型号和分阶段耗时见[测量记录](build-compare.txt)。

## 端到端结果

下表为进程墙钟时间中位数，单位为毫秒。每组预热两次，轮换三个驱动的执行顺序，测量 11 次。包括启动、读取、生成代码和链接。每轮计时结束后执行产物并检查退出码。没有清空操作系统页缓存。

| 工作负载 | 旧 Deox | 新 Deox | rustc |
|---|---:|---:|---:|
| 简单函数 O0 | 29.994 | 10.544 | 46.532 |
| Box、Vec、String O0 | 34.772 | 14.698 | 51.821 |
| 400 个泛型实例 O0 | 46.548 | 11.957 | 75.485 |
| 400 个运行时函数 O0 | 46.524 | 26.018 | 72.809 |
| 400 个运行时函数 O2 | 59.836 | 49.721 | 65.467 |
| 同一调用链 O0，无改动 | 9.269 | 2.052 | 53.714 |
| 同一调用链 O0，只改一个函数 | 46.985 | 15.003 | 67.910 |

完整构建关闭增量缓存。warm 和 edit 使用 `--cache-dir` 与 `rustc -Cincremental`，每组从独立空目录开始。每次 edit 为 f100 写入一个此前未使用过的值，退出码随之变化。直接调用 rustc，未计入 Cargo 或 rustup。Cargo 可在未修改源码时跳过 rustc，所以 warm 数据不代表 cargo build。O0 指未优化等级，双方均未开启额外调试符号。

泛型样例对 400 种定长数组求大小并累加，结果是常量。Deox 在验证 MIR 后将其折叠，LLVM IR 从 217665 字节降至 241 字节。运行时样例用进程 ID 作为输入，保留 400 个函数调用。直线标量路径直接生成 SSA，IR 从 247149 字节降至 47917 字节。容器样例的操作和结果相同，Deox 使用带单次分配上限的分配器，Rust 使用标准库默认分配器。两种语言的类型检查、运行库与生成物并不完全相同，结果仅适用于这些工作负载。

## 复测

先安装 Pixi 环境和主机 C 工具链。可选的 Wild 0.10.x 应在编译 deox 前装到 Cargo 的 bin 目录。小型 LLVM 工具需主机链接器、libstdc++ 和 llvm-config 列出的系统开发库。检查 `--timings` 中是否有 `LLVM debug codegen`。

```sh
mkdir -p target/baseline-src
git archive a96dc9b | tar -x -C target/baseline-src
pixi run cargo build --locked --release --manifest-path target/baseline-src/Cargo.toml --target-dir target/baseline
pixi run cargo build --locked --release
pixi run python3 scripts/build_compare.py target/baseline/release/deox --rustc "$(rustup which rustc)"
```

分阶段计时通过单独调用 `--timings` 获得，不能直接相加作为端到端时间。程序退出码校验、读取 IR 大小和打印结果都在端到端计时区间外。
