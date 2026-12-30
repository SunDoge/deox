# 用 Deox 编写 Plico 桌面界面

[计数器](../examples/plico/src/main.dx) 在 Deox 中声明布局、文字和按钮，处理点击并维护业务状态。Rust 宿主使用 Plico 的 `TreeView`、桌面事件循环和 wgpu 渲染。它是独立的 Cargo 工程，编译 Deox 本身不需要 Plico、窗口系统或 Wasmtime。

## 运行

在 Deox 仓库根目录执行。当前在 Linux x86-64 和 Plico `1560e7b7` 上验证。需要已有 Rust 工具链、Pixi、Plico 的桌面系统依赖和可用的 Vulkan 设备或软件驱动。

```sh
pixi install --locked
export PLICO_DIR=/path/to/plico
pixi run plico
```

本机默认布局是 `code/rust/deox` 与 `code/projects/plico`，这种布局可以省略 `PLICO_DIR`。[启动脚本](../scripts/plico.py) 在 `target/plico/checkout` 建立到本地 Plico 源码的符号链接。使用其他 Plico 版本时需要核对接口和 [宿主锁文件](../rust/deox-plico/Cargo.lock)。可用 `DEOX` 指定已经构建好的编译器。

1. 点击 Local A 的加号。只有这一张卡片增加。再点击 Shared A，Shared B 跟着变化。
2. 修改 `examples/plico/src/main.dx` 中的 `"Counters"` 并保存。观察窗口标题下方的文字和原有计数。
3. 把 `return value + 1` 改成 `return value + 5` 并保存。再次点击加号可以验证新步长。
4. 试着保存一处语法错误。诊断会出现在终端，原窗口仍能处理点击。修复并保存即可继续。

其他入口可以直接传给三个任务。复制示例时记得调整 [deox.toml](../examples/plico/deox.toml) 中到 [plico 包](../packages/plico/src/lib.dx) 的相对路径。

```sh
pixi run plico examples/plico/src/main.dx
pixi run plico-capture examples/plico/src/main.dx
pixi run plico-build examples/plico/src/main.dx
target/plico/deox-plico
```

`plico-capture` 默认生成 `target/plico/preview.png`，可以用 `DEOX_PLICO_CAPTURE` 改路径。使用 Plico 原生场景文件可以按语义标签重放输入。相同标签通过从零开始的 `occurrence` 区分。

```sh
DEOX_PLICO_SCENARIO=examples/plico/clicks.json pixi run plico-capture
```

## Deox 接口

```deox
import plico;

fn view(state: &State, output: &mut [u8], snapshot: &[u8]) -> usize {
    let mut ui = plico.Ui.new(output, snapshot)
    ui.column(24, 16) [state] |page| {
        page.text("Counters", 26, 700)
        page.grid(2, 16) [state] |cells| {
            counter(&mut *cells, 10, "Local A", state.local_a)
            counter(&mut *cells, 20, "Local B", state.local_b)
        }
    }
    ui.finish()
}
```

| 调用 | 约定 |
| --- | --- |
| `column(padding, gap)`、`row(gap)`、`card(padding, gap)` | 用显式捕获列表传入尾随闭包，内边距和间距按 Plico 逻辑像素计算。 |
| `grid(columns, gap)` | 1 到 32 个等宽列。 |
| `text(bytes, size, weight)` | UTF-8，字号为非零 u8，字重为 100 到 900 的整百数。 |
| `button(id, label)`、`primary(id, label)`、`ghost(id, label)` | 同一界面内每个按钮使用唯一且稳定的非零 u32 ID。改文案时可以沿用 ID。 |
| `finish()` | 返回已写入的字节数，容量不足或写入失败返回 0。 |

按钮 ID 直接对应业务事件。0 留给首次声明和重载，处理它时不要重复执行业务副作用。宿主在 Plico 的 `commit_declaration` 阶段投递点击，重新声明依赖该状态的控件。布局和绘制可重用已经解码的树，无需在每个动画帧跨语言调用。当前接口只覆盖上表中的控件。

## 开发与发布

- **开发**。第一次启动构建 Rust 宿主、Wasm 缓冲区适配代码和 Deox 模块。随后监听入口包及其本地依赖包中的 `.dx` 和 `deox.toml`。每次保存只运行 `deox build --emit wasm`，通过临时文件和重命名发布完整模块。Plico 的 `Reloads` 在后台加载候选模块并唤醒窗口。新依赖目录、Rust 宿主和 C 适配代码的变化需要重新启动任务。
- **状态**。开发版的 `deox_ui` 从默认状态开始，用上一次有效的 [`#[persist]` 快照](demand.md) 恢复数据。宿主只持有快照字节和界面值。编译、加载、恢复或首次生成界面失败时保留旧实例。重载期间的点击会进入最近一次成功的状态。快照保存在内存，关闭进程后清空。
- **发布**。`plico-build` 使用 `--release --no-default-features` 构建宿主，链接 Deox `-O2` 静态库，使用自动生成的 Rust 绑定直接调用 `deox_native`。此路径去掉 Wasmtime、文件监听、快照和预览入口。当前模板的 `State` 必须是 [C 兼容记录](ffi.md)，宿主保留这个记录，Deox 在首次调用时写入默认值。两条路径共用 `initial`、`update` 和 `view`。发布程序仍然依赖平台的桌面库，尚未启用跨语言 LTO。

开发用的 [Wasm 适配代码](../packages/plico/buffers.c) 实现 Plico 的 `export_buffers!` 接口，ABI 版本为 `0x44580001`。请求和回复各有 64 KiB。请求是小端 u32 事件 ID 和之前的快照。回复是小端 u16 快照长度、快照和界面指令。原生回复使用相同的指令格式，快照长度为 0。[宿主](../rust/deox-plico/src/frame.rs) 在替换界面前检查长度、UTF-8、按钮 ID、布局配对、32 层深度和 4096 个节点的限制。仅用于可信的本地开发代码，未限制模块执行时间，不能用它运行不受信任的插件。

## 验证和计时

```sh
pixi run plico-check
pixi run plico-bench
pixi run plico-bench --rust
```

[测试脚本](../scripts/plico_test.py) 需要 `xvfb-run`、`xauth`、`xdotool` 和 libX11。存在 Mesa lavapipe 时默认使用软件 Vulkan。桌面输入在独立 Xvfb 中发送，临时副本接收源码编辑。检查覆盖 Deox 单元测试和运行时检查、Rust 解码测试、Wasm 与原生点击截图对比、编译失败、坏模块和无效界面回退、字段改名恢复及依赖编辑。

`--rust` 另外通过 Git 导出本地 Plico 的 HEAD，在空目标目录用已下载的依赖离线构建该版本的 `examples/counter.rs`。直接使用 rustup 指向的 Cargo 和 rustc，开启增量编译，沿用项目的 dev 优化级别和行号信息。对照依赖该示例的源码结构。

### 本机实测

Linux x86-64，Core Ultra 9 285K，LLVM 23.1.7，Rust 1.101.0，Plico `1560e7b7`，软件 Vulkan 和 Xvfb。每种修改先预热 2 次，后测 21 次，每次改一个不同的值。以下为毫秒，P50 / P95。

| 保存后的观察点 | Deox 开发版 | Rust counter |
| --- | ---: | ---: |
| 改文案，完成构建 | 27.46 / 28.38 | 727.23 / 742.66 |
| 改文案，Plico 完成控件声明 | 31.46 / 32.95 | 未单独测量 |
| 改文案，窗口出现新文字 | 33.67 / 35.31 | 1162.56 / 1181.82 |
| 改加号的步长，完成构建 | 27.54 / 28.54 | 661.14 / 671.02 |
| 改加号的步长，Plico 完成控件声明 | 31.79 / 32.79 | 未单独测量 |

Deox 从文件替换开始观测控件声明和像素，构建列仅计后台 Deox 进程及模块发布。Rust 从文件替换计到 Cargo 返回，文案测试再启动新窗口。Deox 复用原窗口和计数，Rust 用原项目的进程重启方式，两份计数器的布局、文字略有不同。可见时间取 X11 读回标题区域的像素变化，包含软件渲染和采样开销，不含物理显示器扫描。仅改步长时画面内容不变，Deox 在计时后点击按钮核对每个新步长。原始样本写入 `target/plico/timings.json` 和 `target/plico/rust-timings.json`。

首次构建单独计时。依赖已下载，使用空 Cargo 目标目录和直接工具链，每项仅测 1 次。开发宿主包含 Plico 和 Wasmtime，构建耗时 44.38 秒。原生发布版含 Deox 静态库，构建耗时 32.42 秒。Rust counter 的 dev 构建耗时 44.85 秒。各项未计安装环境、构建 Deox 编译器和首次启动窗口。宿主与 Plico 工作区使用各自的 Cargo profile，以上数据只描述这台机器上的开发流程。
