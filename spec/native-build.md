# LLVM 函数缓存与 Plico 独立链接实测

在 [Plico 计数器](../examples/plico/src/main.dx) 中改一次按钮步长，包含 Pixi 启动的原生预览构建中位数为 **171 ms**，发布为 **385 ms**。两个版本的 Plico 程序都由 Rust 工具链的 LLD 23.1.8 链接，已核对 ELF 的 `.comment`。改业务函数时可以跳过 Cargo、rustc 和未改函数的 LLVM 代码生成。发布版仍对 Deox 业务模块整体执行 -O2。

## 日常编辑

以下各项包含完整的 `pixi run plico-build` 命令、编译器检查和产物发布，宿主已准备好。单位为毫秒，表内为 P50 / P95。每种编辑先预热两次，再独立启动 11 次。P95 取从小到大排列的第 ⌈0.95 × n⌉ 个样本，本次即 11 次中的最大值。

| 新版完整命令 | 改文案 | 改按钮步长 | 源码无变化 |
| --- | ---: | ---: | ---: |
| 预览 `--preview` | 170.96 / 176.53 | 171.15 / 178.76 | 150.91 / 154.94 |
| 发布 | 385.31 / 396.31 | 385.24 / 397.44 | 149.72 / 153.95 |

只调整 JSON 状态时，可以直接运行已有的预览程序，跳过上面的构建。复制预览时要保留同目录的 `libdeox_plico_preview.so`。发布程序静态链接 Rust 宿主，仍依赖系统桌面库。

## 优化前后

对比 `1fcefb5` 和 `facec92`。以下均在同一个 Pixi 环境内启动进程，排除 Pixi 自身的启动时间。Plico 行从启动 `python -B scripts/plico.py build` 计到程序发布并退出。指定预先编译好的 release 版 Deox 和直接的 Cargo、rustc 路径，沿用同一 Plico 源码及构建配置。旧版按每次应用变动重建 Rust 程序，新版复用[独立宿主和入口](plico.md#编译和发布)。

| Plico 构建 | 优化前 P50 / P95，ms | 优化后 P50 / P95，ms | 中位数加速 |
| --- | ---: | ---: | ---: |
| 预览，改文案 | 1412.48 / 1434.25 | 59.89 / 61.81 | 23.58× |
| 预览，改按钮步长 | 1410.80 / 1440.90 | 59.23 / 64.24 | 23.82× |
| 预览，无改动 | 207.99 / 214.41 | 34.87 / 36.79 | 5.96× |
| 发布，改文案 | 1060.05 / 1091.58 | 270.35 / 278.97 | 3.92× |
| 发布，改按钮步长 | 1047.61 / 1069.93 | 269.11 / 274.04 | 3.89× |
| 发布，无改动 | 205.66 / 217.75 | 34.96 / 36.25 | 5.88× |

预览每次在计时后实际启动程序、注入状态并回放点击，检查 PNG、标题和计数。发布每轮校验二进制摘要随编辑变化、无改动时一致。`plico-check` 另在 Xvfb 中验证真实窗口点击、错误接口保留上次产物、修改状态字段重编入口和 JSON 变化免链接。以上时间不包括窗口启动和渲染。

### 首次构建

每项只测一次。空 Cargo 目录使用已下载的依赖、禁用编译包装器，预览和发布分别用独立目录。未清操作系统页缓存。两版首次预览在相同状态下的 PNG 逐字节相同。

| 条件 | 优化前 | 优化后 |
| --- | ---: | ---: |
| 空 Cargo 目录，预览 | 32.266 s | 32.106 s |
| 空 Cargo 目录，发布 | 31.955 s | 31.670 s |
| 对应宿主已构建，首次构建另一份应用，预览 | 1378.19 ms | 98.65 ms |
| 对应宿主已构建，首次构建另一份应用，发布 | 1041.54 ms | 281.92 ms |

全新环境中，Rust 桌面依赖仍占主要时间。需要为多个应用共用时，可用 `plico-build --host-only` 分别准备两种宿主。

## 函数级增量

脚本生成 1,000 个各做一次加法的函数和一个入口，用 `getpid()` 引入运行时输入，依次调用所有函数。每次只改中间一个函数的加数。计时涵盖原生 -O0 编译器进程、缓存和链接，计时后验证退出码。前后两版都支持 `--function-cache`。这次把逐个落盘的函数对象合成一个带索引的归档，批量并行生成缺失对象，缩小了声明和布局变化的失效范围。

| 1,001 个函数 | 优化前 P50 / P95，ms | 优化后 P50 / P95，ms |
| --- | ---: | ---: |
| 函数缓存，空目录 | 303.68 / 327.08 | 39.18 / 42.13 |
| 函数缓存，改一处 | 81.06 / 83.46 | 22.71 / 26.38 |
| 函数缓存，无改动 | 32.16 / 34.09 | 3.37 / 4.51 |
| 默认分组，空目录 | 42.75 / 44.15 | 23.36 / 25.36 |
| 默认分组，改一处 | 18.51 / 20.20 | 17.90 / 18.34 |
| 默认分组，无改动 | 2.06 / 2.51 | 2.31 / 2.78 |

单处编辑复用 1,000 个函数，只生成 1 个。显式 `--cache-dir` 的分组模式复用 15 组，重新生成 1 组。小函数很多时，分组减轻了归档和链接负担。无改动的分组样本中位数上升 0.25 ms。两种模式在源码变化时都运行前端，见[当前的自动缓存策略](incremental.md#默认策略)。

另用 [gui_bench.py](../scripts/gui_bench.py) 检查带字符串、格式化、数学和时间操作的单帧程序。52 个函数使用函数缓存时，空目录构建中位数从 47.74 ms 降到 22.10 ms，改逻辑从 18.56 ms 降到 16.64 ms。这个样例不包含桌面宿主。

## 复测

环境为 Linux x86-64、Core Ultra 9 285K、Pixi LLVM 23.1.7、Rust 1.101.0、Plico `1560e7b7`。桌面测试使用软件 Vulkan。数据只代表这些样例及这台机器。[原始记录](native-build.csv) 中 `before` 和 `after` 使用直接工具链，`pixi` 记录新版完整命令。未改动时直接恢复源码快照，因而没有按单元统计的打点。

```sh
export PLICO_DIR=/path/to/plico
pixi run native-bench scalar
pixi run native-bench scalar --groups
pixi run native-bench preview
pixi run native-bench release

# 从 Pixi 环境外测量日常命令，使用 Python 3.11 或更高版本
python3 -B scripts/native_bench.py preview --pixi
python3 -B scripts/native_bench.py release --pixi
```

[脚本](../scripts/native_bench.py) 在临时副本中修改源码。可用 `--rounds` 调整轮数，`--out` 保存每轮耗时和构建日志。要复测前后版本，在两个独立的源码目录中分别构建编译器，不要共享编译器的 Cargo 目标目录。保持 `PLICO_DIR` 为绝对路径。在同一个 `pixi shell` 内运行下列命令。旧版使用临时检出，旧脚本会覆盖该目录的默认应用产物。

```sh
# 在新版仓库根目录的 pixi shell 中执行
BASE=$(mktemp -d)
git archive 1fcefb5 | tar -xf - -C "$BASE"
BENCH="$PWD/scripts/native_bench.py"
export CARGO="$(rustup which cargo)" RUSTC="$(rustup which rustc)"
export CARGO_NET_OFFLINE=true
unset RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER
for tree in "$PWD" "$BASE"; do
    (
        set -e
        cd "$tree" || exit 1
        "$CARGO" build --release --locked --bin deox --target-dir target
        export DEOX="$PWD/target/release/deox"
        python -B scripts/plico.py build --preview
        python -B scripts/plico.py build
        legacy=
        if [ "$tree" = "$BASE" ]; then legacy=--legacy; fi
        python -B "$BENCH" scalar
        python -B "$BENCH" scalar --groups
        python -B "$BENCH" preview $legacy
        python -B "$BENCH" release $legacy
    )
done
```
