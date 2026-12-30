# 用 Deox 编写 Plico 桌面界面

[计数器](../examples/plico/src/main.dx) 用 Deox 声明布局、文字、按钮和业务状态。Rust 宿主通过 Plico 的 `TreeView`、桌面事件循环和 wgpu 绘制界面。编译器与宿主分属两个 Cargo 工程。单独编译 Deox 无需桌面依赖。

## 原生窗口和无窗口截图

在 Deox 仓库根目录运行。当前用 Linux x86-64 和 Plico `1560e7b7` 验证，需要 Rust、Pixi、Plico 桌面系统依赖和可用的 Vulkan 设备或软件驱动。

```sh
pixi install --locked
export PLICO_DIR=/path/to/plico
pixi run plico --state '{"local_a":42,"shared":17}'
pixi run plico-capture --state examples/plico/state.json -o target/plico/preview.png
printf '%s\n' '{"local_b":-3}' | pixi run plico-capture --state -
```

本机默认布局为 `code/rust/deox` 与 `code/projects/plico`，此时可省略 `PLICO_DIR`。[启动脚本](../scripts/plico.py) 在 `target/plico/checkout` 创建指向本地 Plico 的符号链接。可用 `DEOX` 指定现成的编译器。所有任务都可传入其他入口文件，如 `pixi run plico-capture examples/plico/src/main.dx`。复制示例时需要调整 [deox.toml](../examples/plico/deox.toml) 到 [plico 包](../packages/plico/src/lib.dx) 的相对路径。

窗口与截图默认使用同一原生预览，直接链接 Deox 静态库，没有文件监听或 Wasmtime。截图默认写入 `target/plico/preview.png`，默认尺寸 640 × 480。每次启动都从新状态开始，关闭后不会自动写盘。更改 JSON 不会触发重新链接。

## 状态注入

`--state` 接受 JSON 对象、UTF-8 文件路径或表示标准输入的 `-`。示例的[初始状态文件](../examples/plico/state.json) 为

```json
{"local_a":42,"local_b":-3,"shared":17}
```

界面首次声明时 Local A 为 42，Local B 为 −3，Shared A 和 Shared B 共用 17。点击任意共享计数器的加号，两个共享值都会变成 18。启动时只注入一次，后续操作从最新状态继续。

- 每个字段先取 Deox `initial()` 的默认值，再应用场景文件的 `state`，最后应用 `--state` 的同名字段。
- 入口文件定义 `#[persist] struct State`。可注入单层的 i32、i64、u8、u32、u64、usize、f32、f64、bool 和 UTF-8 String。整数要求 JSON 整数且在类型范围内。字符串适用于预览快照，发布示例的 C 布局另有限制。
- 字段标有 `#[rename("old")]` 时使用 `old`。标有 `#[transient]` 的字段不参与注入。未知字段、类型错误、数值越界或过大的快照使程序以非零状态退出。自动化调用应检查退出码后再读取 PNG。
- 编译器用 [`#[persist]` 的字段定义](demand.md) 在调试版 Rust 绑定里生成 `__deox_persist::State`。宿主按这些键只编码指定字段。Deox 首次执行 `deox_ui(0, previous, out)` 时构造初始值并恢复补丁，然后执行一次 `view`。事件 0 负责声明界面，示例会跳过业务事件处理。

### 复现场景和点击

```sh
pixi run plico-capture --state examples/plico/state.json \
  --scenario examples/plico/clicks.json -o target/plico/after.png
```

[点击场景](../examples/plico/clicks.json) 按语义标签重放四次点击，同名按钮用从 0 开始的 `occurrence` 区分。最终 Local A 为 43，Local B 为 −4，两个共享值均为 19。也可以将状态直接写入场景文件，和视口、时间及输入步骤一起版本管理。

```json
{
  "version": 1,
  "viewport": {"width": 640, "height": 480, "scale": 1.0},
  "state": {"local_a": 42, "shared": 17},
  "steps": [
    {"after_ms": 0, "command": {"action": "click", "role": "button", "label": "+", "occurrence": 0}}
  ],
  "time_ms": 100
}
```

### 让 agent 重复执行同一份程序

```sh
pixi run plico-build --preview
DEOX_PLICO_STATE=@examples/plico/state.json \
  DEOX_PLICO_CAPTURE=target/plico/first.png target/plico/deox-plico-preview
DEOX_PLICO_STATE='{"local_a":99}' \
  DEOX_PLICO_CAPTURE=target/plico/second.png target/plico/deox-plico-preview
```

预构建后直接运行可跳过 Pixi、Cargo 和 Deox 编译器。程序读取 `DEOX_PLICO_STATE` 时把 `@路径` 当作文件，`-` 当作标准输入，其他内容按 JSON 解析。还可设置 `DEOX_PLICO_SCENARIO` 和 `DEOX_PLICO_TRACE=1`。开启跟踪时每次状态更新输出 `PLICO_DECLARED` 文本列表和 `PLICO_IDENTITIES` 标识对，便于自动断言。修改 Deox 源码后重新运行预构建命令。

## 控件和组件

```deox
import plico;

#[component]
fn counter(ui: &mut plico.Ui, action: u32, title: &[u8]) {
    ui.card(18, 12) [title, action] |card| {
        card.text(title, 15, 600)
        card.primary(action, "+")
    }
}

fn page(ui: &mut plico.Ui) {
    counter(&mut *ui, 11, "Local A")
    counter(&mut *ui, 21, "Local B")
}
```

| 调用 | 约定 |
| --- | --- |
| `column(padding, gap)`、`row(gap)`、`card(padding, gap)` | 用显式捕获列表传入尾随闭包，间距以 Plico 逻辑像素计算。 |
| `grid(columns, gap)` | 1 到 32 个等宽列。 |
| `text(bytes, size, weight)` | UTF-8，字号为非零 u8，字重为 100 到 900 的整百数。 |
| `button(action, label)`、`primary(action, label)`、`ghost(action, label)` | 每个按钮使用全界面唯一的非零 u32 业务事件号。 |
| `keyed(key)` | 用业务键区分重复的组件或列表行，不增加布局节点。 |
| `finish()` | 返回已写字节数，容量不足或写入失败时返回 0。 |

`WidgetKey` 标识同一父节点下的控件，Plico 用它匹配已有的 `NodeId`。按钮的 `action` 单独交给业务代码，宿主在 `commit_declaration` 阶段投递。改文案、显示值和事件号都不会改变控件的键。

[调用点标识](comptime.md) 在编译期计算。函数名、逻辑模块和对同一函数的调用序号参与计算，注释和行号不影响结果。`#[component]` 借助 `std.component.ComponentScope` 为各次静态调用建立独立作用域。改动父级、重命名定义、增删或重排同类调用时，标识可能变化。循环内的同一行代码共享一个调用点，应使用稳定的业务主键。

```deox
struct RowId { project: u32, row: u32 }
impl plico.WidgetKey for RowId {
    fn widget_key(&self) -> u64 { (u64(self.project) << 32u64) | u64(self.row) }
}

fn rows(ui: &mut plico.Ui) {
    for row in [7u32, 9u32] {
        ui.keyed(RowId(3, row)) [] |item| { item.text("Item", 14, 400) }
    }
}
```

u8、u32、u64、usize、i32、i64 都可直接作为键。业务结构体实现 `plico.WidgetKey` 即可，`impl WidgetKey` 在编译期静态分发。重复的兄弟键会导致整帧被拒绝。

## 编译和发布

```sh
pixi run plico-build
target/plico/deox-plico
```

- 原生预览使用 Deox `--profile debug -O0` 和启用 `preview` 的 Rust 宿主。宿主保留最新一次成功返回的快照和界面数据。
- 发布任务把 Deox `--profile release -O2` 的静态库与 `--release --no-default-features` 的宿主链接，直接调用 `deox_native`。发布程序不读取预览状态、场景或截图环境变量，不含快照派生、文件监听和 Wasmtime。示例的 `State` 需符合 [C 兼容记录](ffi.md) 约束。发布程序仍依赖平台桌面库，尚未启用跨语言 LTO。
- 已有的 Wasm 开发宿主可用 `pixi run plico --watch` 单独启动，不能与 `--state` 同用。其[缓冲区适配代码](../packages/plico/buffers.c) 使用 ABI `0x44580002`。

回复按小端序写入 u16 快照长度、快照和界面指令。每条非结束指令由 u8 标签、u64 控件键和负载组成，结束标签 0 没有键。发布版快照长度为 0。单次回复上限为 64 KiB，快照最多 65532 字节，另需留出界面指令空间。[宿主](../rust/deox-plico/src/frame.rs) 在提交整帧前检查长度、UTF-8、事件号、控件键、布局配对、32 层深度和 4096 个节点的限制。只运行可信的本地代码。

## 验证

`pixi run plico-check` 检查原生窗口、状态注入和发布程序。需要 `xvfb-run`、`xauth`、`xdotool` 和 libX11。存在 Mesa lavapipe 时默认使用软件 Vulkan。[测试脚本](../scripts/plico_test.py) 在临时副本上修改测试输入，验证首帧、状态覆盖、截图一致性、输入错误、真实点击、挂载稳定性和仅改 JSON 时的二进制复用。

`pixi run plico-check --watch` 额外运行原有 Wasm 兼容性测试。原有的 `pixi run plico-bench` 和 `pixi run plico-bench --rust` 测量 Wasm 编辑到窗口可见的时间。

`--rust` 另外通过 Git 导出本地 Plico 的 HEAD，在空目标目录用已下载的依赖离线构建该版本的 `examples/counter.rs`。直接使用 rustup 指向的 Cargo 和 rustc，开启增量编译，沿用项目的 dev 优化级别和行号信息。对照依赖该示例的源码结构。

### Wasm 开发宿主历史数据（6f2cdc0）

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
