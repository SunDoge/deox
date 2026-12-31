# 用 Deox 编写 wgpu 规模的程序需要编译多久

在 24 核 Core Ultra 9 285K 上，调用密度接近 wgpu 的 **22.1 万行 Deox 合成程序**从源码到原生可执行文件，Debug 冷编译中位数为 **0.942 秒**，`-O2` 为 **2.050 秒**。每轮从空的编译器缓存开始，包含进程启动和链接。下面给出了规模定义、[原始样本](scale.csv)及复测方法。

程序自己完成资源范围检查、地址与多重采样掩码计算、命令编码、堆上向量维护和校验和计算。所有生成的函数都可达。没有链接预编译 wgpu。它没有实现着色器解析、优化器、GPU 驱动、真正的图形 API、线程间资源同步或完整依赖树。重复的结构和规则的调用关系也比真实图形库更容易分组。结果只回答这两种工作负载的编译成本，不能据此承诺实际移植的工期、性能或编译时间。

## 规模怎么定

从 [Plico 宿主锁文件](../crates/deox-plico/Cargo.lock)中取 31.0.1 版本的 `wgpu`、`wgpu-types`、`wgpu-core`、`wgpu-hal`、`wgpu-sync`、`wgpu-naga-bridge`、`naga` 和 `naga-types`。Linux 组取本机 Plico 构建时 rustc 的 `.d` 文件列出的各包 `src/` 下的 Rust 源文件。全量组取这八个 `src/` 下的全部 Rust 源文件，包含互斥的平台实现，作为更大的压力样本。

用 tokei 统计 Rust 代码行数，用 syn 遍历语法树统计带函数体的自由函数、方法和 trait 默认实现、显式泛型函数、结构体和枚举，以及函数调用和方法调用表达式。泛型计数含显式生命周期。统计保留文件内部未激活的 `cfg` 分支，不展开宏，不含其他第三方依赖。合成程序用非空源码行数计量，调用点按相同逻辑的 Rust 源码用同一套 syn 规则统计。

| 规模 | 文件 | 函数 | 其中显式泛型 | 结构体与枚举 | 代码行 | 调用点 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| wgpu Linux 文件集 | 316 | 4,857 | 442 | 1,265 | 132,155 | 36,032 |
| 合成 Linux 普通组 | 316 | 4,857 | 442 | 1,265 | 126,833 | 12,635 |
| 合成 Linux 高调用密度组 | 316 | 4,857 | 442 | 1,265 | 127,098 | 35,698 |
| wgpu 全量文件集 | 558 | 7,288 | 560 | 1,829 | 230,017 | 57,025 |
| 合成全量普通组 | 558 | 7,288 | 560 | 1,829 | 220,043 | 24,303 |
| 合成全量高调用密度组 | 558 | 7,288 | 560 | 1,829 | 220,550 | 57,760 |

[生成器](../scripts/graphics_scale.py)把每批命令放在单独模块中，每个批次用独立的记录类型、借用方法、泛型选择器、`Option` 匹配和 `Vec<i32>`。全量组多处理一个绑定平面。`--dense` 把常用运算提取到共享模块，同时保持文件、函数、泛型和记录类型的总数。两组对批次的划分略有不同。

## 从源码到原生程序

下表按五轮中位数给出毫秒数。每个单元格依次为 **Deox / Rust**。Debug 对应 `-O0`，Release 对应 `-O2`。首次启用增量与普通冷构建分别测量。编辑为改变第一个模块里一个参与运算的常量。

| 工作负载 | Debug 冷构建 | 首次启用增量 | 编辑后 Debug | Release 冷构建 |
| --- | ---: | ---: | ---: | ---: |
| Linux 普通 | 562.96 / 1374.97 | 581.39 / 1746.86 | 481.43 / 588.99 | 1113.76 / 1999.78 |
| Linux 高调用密度 | 564.29 / 1242.57 | 574.86 / 1577.42 | 475.08 / 607.55 | 1122.31 / 1893.93 |
| 全量普通 | 974.93 / 2263.57 | 952.60 / 2797.20 | 796.25 / 925.44 | 2027.11 / 3349.57 |
| 全量高调用密度 | 941.65 / 2111.94 | 947.91 / 2606.18 | 810.91 / 939.62 | 2050.17 / 3162.42 |

全量高调用密度组五轮 Debug 冷构建分布在 925–961 ms，Release 在 2022–2088 ms。本机测得的 1 秒余量有限。Debug 编辑后复用 49 组中的 48 组。超过 4096 个单元时 `--function-cache` 会分组，前端仍重新执行。分析、特化、MIR、打印 IR 和计算缓存键占据了编辑后耗时的大部分。这个结果也解释了为什么增量优势小于冷构建优势。

### 变化来自哪里

普通组使用相同的生成输入复测了三个编译器提交。数字为五轮中位数，单位为毫秒。

| 工作负载 | 7e351e4 Debug | b516a02 Debug | 7e351e4 Release | 3b6887b Release | b516a02 Release |
| --- | ---: | ---: | ---: | ---: | ---: |
| Linux | 847.04 | 562.96 | 16593.09 | 7166.04 | 1113.76 |
| 全量 | 1508.32 | 974.93 | 63910.59 | 13627.55 | 2027.11 |

- `7e351e4` 的全量普通组把约 63.13 秒花在一个 Clang 进程中。大量只调用一次的内部函数反复内联，形成极大的函数。这个极端情况放大了相对收益。
- `3b6887b` 为类型名和复用的类型参数建索引，并按 MIR 规模限制单次使用的调用子树继续内联，仍只启动一个 Clang。全量普通组 Release 的特化与编译期求值从约 168 ms 降到 60 ms。
- `b516a02` 的 Debug 批处理会交错分发大小不同的函数。原生 `-O2` 可执行文件按调用关系和 IR 字节数分组，本机使用 12 个单元。每个单元可向 LLVM 提供有限数量的共享小函数体供内联。定义只保留一份，缓存键包括导入的函数体。编译器还省去空析构和可以静态证明多余的算术检查。全量普通组的 Debug 代码生成由 699 ms 降到 321 ms，链接仍约 52 ms。

`--codegen-units=1` 可以在同一编译器上保留整模块优化。它仍包括前端优化和内联规模限制。需要跨模块优化的程序应对照实测运行时间与体积。静态库、对象文件、跨平台、运行时诊断和 `-Os`、`-Oz` 沿用各自的代码生成路径。

单独编译旧提交时使用同一锁定的 Pixi 环境，以 `DEOX_DIST=1` 构建 release 版驱动并放置对应的 `deox-llc`，使链接路径与发行包相同。`b516a02` 的数据来自解压后的发行包。后续打包改动清除了构建机路径和 WASI 调试信息。

## 运行时间和代价

每次启动后从固定种子 31657 开始，连续执行 3000 轮。表中是预热一次后交替运行 13 次的时间中位数，包含进程启动。每次结果都和 Python 独立计算的值比对。这里仅包含 CPU 计算与容器操作，未向 GPU 提交任何工作。

| 工作负载 | Deox 单组 ms | Deox 自动分组 ms | Rust ms | Deox 单组 / 自动分组字节 |
| --- | ---: | ---: | ---: | ---: |
| Linux 普通 | 47.17 | 47.60 | 77.66 | 463224 / 491824 |
| Linux 高调用密度 | 46.16 | 46.72 | 74.97 | 463192 / 488888 |
| 全量普通 | 93.53 | 95.67 | 148.82 | 958944 / 991408 |
| 全量高调用密度 | 99.28 | 100.23 | 152.76 | 958912 / 992544 |

这些样本的自动分组版本相对同版单组多用约 0.9%–2.3% 运行时间，文件大约 3.4%–6.2%。不同编译器的运行库链接与符号保留不同，文件大小只在 Deox 两种设置之间比较。

## 增量缓存占用

在全量高调用密度组里，使用一个空缓存目录完成首次编译，再连续修改同一个常量。每次都运行并验证产物。下表以 MiB 统计缓存文件的逻辑字节数，硬链接去重。输出目录中的应用程序单列。未计入编译器、工具链、Cargo 依赖、源码、临时文件和操作系统缓存。

| 构建方式 | 编辑次数 | 初次缓存 | 最终缓存 | 最终文件数 | 应用程序 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 发行版 Debug 函数缓存 | 20 | 8.36 | 8.36 | 1 | 5.63 |
| Pixi 开发版 Debug 函数缓存 | 20 | 13.98 | 13.98 | 2 | 5.62 |
| 发行版 Debug 普通目标文件缓存 | 20 | 7.90 | 11.06 | 90 | 5.63 |
| rustc Debug 增量 | 20 | 86.25 | 86.27 | 260 | 7.30 |
| 发行版 `-O2` 普通目标文件缓存 | 5 | 1.04 | 1.67 | 23 | 0.95 |
| rustc `-O2` 显式启用增量 | 5 | 88.59 | 88.61 | 517 | 5.35 |

原生 Debug 项目和测试现在[默认启用增量快照](incremental.md#默认策略)。批量 LLVM 后端的自动缓存和显式 `--cache-dir DIR --function-cache` 共用归档机制，一个入口的最新函数或分组归档占用一个 `.dxf` 文件。Pixi 直接链接会再保存一份可执行文件。原先每次改动都新建一个 `.dxe`，上述 20 次编辑累计到 126.46 MiB。现在同一工具链、入口和构建模式会替换上一次链接快照。依然校验目标文件内容、链接参数和依赖文件。旧编译器留下的缓存不会自动删除。

本次编辑没有改变目标文件的大小。增加代码、入口或更换工具链仍可能增加占用。只传 `--cache-dir` 时，目标文件与索引会保留多个版本，尚无总容量上限。Deox 修改后仍重跑前端，rustc 缓存还包括编译查询等中间数据。这里的数字不代表完整的 Cargo `target/` 或 Plico 宿主的占用。

另测了仓库里的 [Plico 计数器](../examples/plico/src/main.dx)。按[原生预览](../scripts/plico_native.py)的参数构建业务代码，连续将标题从 `Counters` 改为 `Counter01` 到 `Counter20`。每次静态库的内容都不同，Rust 接口保持不变。函数快照和 Rust 绑定快照各占一个文件，首次合计 101,753 字节，最后合计 101,737 字节，均约 99.4 KiB。此前每个源码版本会额外留下一个绑定文件。Rust 宿主、链接产物和外部包另计。

## 复测

本机为 Debian 13、Linux x86-64、24 个可用 CPU。Deox 使用 release 模式构建的发行版驱动和 LLVM/Clang 23.1.7。直接运行 rustc 1.101.0，LLVM 23.1.8，使用 Rust 2024 edition，`-Copt-level=0` 或 `2`、`-Cdebuginfo=0`、`-Coverflow-checks=off`，关闭溢出检查用来匹配 Deox 的 i32 加乘语义。两个工具链均使用默认目标及其正常的链接流程。冷构建不启用编译器增量缓存。增量分别传入 `--function-cache --cache-dir` 和 `-Cincremental`，每轮新建缓存目录。

[计时脚本](../scripts/scale_bench.py)预热一次后交替两种编译器的执行顺序，不清空系统文件缓存。计时从启动编译器到生成可执行文件并退出，不含准备源码、安装工具链、Pixi、Cargo 或运行产物。每次编译后使用进程 ID 提供运行时输入，并用 Python 校验输出。Rust 对照也是相同逻辑的合成程序，不包含真实 wgpu 依赖树。

当前脚本用 `--no-cache` 测冷构建。Debug 增量默认使用自动策略，每轮都给 Deox 子进程分配独立的空缓存目录，依次测试首次写入、无改动重编和单处编辑。可给脚本加 `--function-cache` 复测上表的显式函数缓存，或加 `--object-cache` 对比普通目标文件缓存。下面两个全量图形样本都超过 4096 个定义，自动策略和显式函数缓存都采用分组。

```sh
pixi run --locked package
mkdir -p target/scale
tag=$(python3 -B scripts/dist/versions.py)
tar -xzf "target/dist/deox-${tag#v}-x86_64-unknown-linux-gnu.tar.gz" -C target/scale
export DEOX="$PWD/target/scale/deox/bin/deox"
pixi run --locked python -B scripts/scale_bench.py --graphics --rust --out target/debug-scale.json
pixi run --locked python -B scripts/scale_bench.py --graphics --rust --release --out target/release-scale.json
pixi run --locked python -B scripts/scale_bench.py --graphics --dense --rust --out target/dense-debug.json
pixi run --locked python -B scripts/scale_bench.py --graphics --dense --rust --release --out target/dense-release.json
pixi run --locked python -B scripts/scale_bench.py --graphics --dense --rust --runtime --rounds 13 --out target/dense-runtime.json
pixi run --locked python -B scripts/scale_bench.py --graphics all --dense --rust --cache-edits 20 --out target/cache-debug.json
pixi run --locked python -B scripts/scale_bench.py --graphics all --dense --object-cache --cache-edits 20 --out target/cache-object.json
pixi run --locked python -B scripts/scale_bench.py --graphics all --dense --release --rust --cache-edits 5 --out target/cache-release.json
env -u DEOX pixi run --locked scale-bench --graphics all --dense --cache-edits 20 --out target/cache-pixi.json
```

已有发行包时可直接指定 `--deox /path/to/deox`。开发时也可取消 `DEOX` 后运行 `pixi run --locked scale-bench --graphics small --rust --rounds 1` 快速校验生成器。开发版的链接器选择可能和发行包不同。省略 `--graphics` 则测量算术函数链及只使用首个模块的情形。后者会触发 Deox 的按需导入，Rust 的 `mod` 仍加载各文件，该数据没有用于上面的对比。
