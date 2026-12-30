# 编译耗时对照

基线为 25955be，已包含无栈协程和 Move。两版使用相同的 Pixi 环境和 Release 配置。每次启动独立 deox 进程，计入源码加载、后端和链接，不含 Pixi、Cargo 和运行产物。每组交替新旧顺序，预热一轮后取七轮中位数，不清理系统页缓存。每轮比对可执行文件全部字节、退出码和输出，检查缓存命中是否符合预期。[原始记录](speed.txt)含环境、每轮耗时及链接中位数。

| 场景 | 小程序 -O0，毫秒 | 小程序 -O2，毫秒 | 千函数 -O0，毫秒 | 千函数 -O2，毫秒 |
|---|---:|---:|---:|---:|
| 关闭缓存 | 38.31 → 25.56 | 41.73 → 28.33 | 94.36 → 81.86 | 109.84 → 93.60 |
| 源码不变 | 23.44 → 8.43 | 23.64 → 8.42 | 36.91 → 10.05 | 35.62 → 9.45 |
| 修改依赖注释 | 23.36 → 8.86 | 23.84 → 8.66 | 36.38 → 22.17 | 36.83 → 21.38 |
| 修改依赖返回值 | 40.80 → 25.84 | 39.25 → 27.23 | 93.67 → 81.59 | 112.01 → 95.13 |

两种程序各含一个依赖。大程序额外生成 1,000 个小函数，形成二叉调用树。优化器可以折叠常量。结果只代表这组负载。

- 构建编译器时通过 Clang 的 `-###` 提取 Pixi 链接命令。运行时检查前缀、工具身份、配置和启动文件。普通构建省去链接阶段的 Clang 进程。用 strace 检查 pick，进程由 deox、clang、clang、ld 减为 deox、clang、ld。工具不匹配、启用自定义环境变量或 trace 时沿用 Clang。
- 源码索引命中后只需恢复目标文件并重新链接。只改注释仍执行前端，可命中 IR 对应的目标文件。修改逻辑后需重新生成整个模块，暂未拆到单函数。

## 复测

在仓库根目录执行，要求已安装 Pixi、Rust、Python 3 和 Git。

```sh
mkdir -p target
base=$(mktemp -d target/baseline.XXXXXX)
git archive 25955be | tar -x -C "$base"
pixi run cargo build --release --manifest-path "$base/Cargo.toml" --target-dir "$base/out"
pixi run cargo build --release
pixi run python3 scripts/speed.py "$base/out/release/deox"
```
