# dxgrep

Linux 上的 Deox 文件搜索示例。默认四个原生工作线程，主线程负责遍历目录，通道传递文件路径。工作线程读取整份文件，跳过含 NUL 或非 UTF-8 内容的文件，不递归跟随符号链接。只在输出命中和错误时锁定共享状态。不同文件之间的输出顺序不固定。

```sh
deox build examples/dxgrep/main.dx -o target/dxgrep
target/dxgrep -j 4 -i 'thread' lib
target/dxgrep -E --json '^pub fn [a-z_]+' lib
target/dxgrep --color -- '-O2' README.md
```

支持单个文件或目录，路径默认是当前目录。普通模式按字面查找，`-i` 忽略 ASCII 大小写，`-E` 使用 libc POSIX 扩展正则。`--json` 每行一个对象，包含 path、line 和 text，优先于颜色。退出码 0 表示命中，1 表示未命中，2 表示参数、模式或文件操作失败。

目录遍历使用 Linux 64 位 ABI，路径需要 UTF-8。通道无容量限制，峰值内存受待处理路径数和并行读取的文件大小影响。符号链接跳过基于枚举时的类型，工具面向普通工程目录。

## 四核开发循环

```sh
taskset -c 2-5 python3 -B examples/dxgrep/bench.py /path/to/deox/bin/deox
```

Linux x86_64，系统 Clang，d3acdf0 打包版。每轮使用空的 Deox 缓存，预热一轮后记录五轮中位数。修改步骤将默认大小写策略从区分改为忽略，每次构建后实际执行程序并检查 JSON 行号。发布构建使用 -Oz --no-cache，体积在 strip 后统计，不包含动态链接的系统库。[原始记录](samples.json)

| Debug 冷构建 | 无改动 | 单次修改 | 发布构建 | 发布体积 | 编译缓存 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 72.38 ms | 16.54 ms | 30.57 ms | 292.04 ms | 35,184 字节 | 498,181 字节 |
