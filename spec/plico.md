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

`Ui` 保存当前帧的输出缓冲区和身份作用域。用 `plico.column()`、`plico.text(...)`、`plico.button(...)` 等工厂函数创建布局和控件，链式调用只修改返回的值。`show` 将控件写入当前帧。样式可以封装为返回具体类型的普通 Deox 函数。

```deox
import plico;

fn heading(title: &[u8]) -> plico.Text {
    plico.text(title).font_size(15).weight(600)
}

struct Counter { action: u32, title: &[u8] }
impl Copy for Counter {}

impl Counter {
    #[component]
    fn show(self, ui: &mut plico.Ui) {
        plico.card().padding(18).gap(12).show(ui) [self] |panel| {
            heading(self.title).show(panel)
            plico.button(self.action, "+").primary().show(panel)
        }
    }
}

fn page(ui: &mut plico.Ui) {
    Counter(11, "Local A").show(ui)
    Counter(21, "Local B").show(ui)
}
```

自定义组件给自己的类型实现 `show` 即可，无需在 `Ui` 上注册。也可以给首个参数为 `&mut plico.Ui` 的普通函数标注 `#[component]`，两种写法都能为内部控件建立独立的身份作用域。

| 类型 | 创建方式 | 配置和显示 |
| --- | --- | --- |
| `plico.Layout` | `column()`、`row()`、`card()`、`grid(columns)` | `padding(n)` 和 `gap(n)` 以逻辑像素计，默认均为 0。网格支持 1 到 32 个等宽列。用 `.show(ui) [捕获列表] \|子上下文\| { ... }` 声明子节点。 |
| `plico.Text` | `text(bytes)` | `font_size(n)` 接受非零 u8，默认 14。`weight(n)` 接受 100 到 900 的整百数，默认 400。用 `.show(ui)` 显示。 |
| `plico.Button` | `button(action, label)` | 可选 `.primary()` 或 `.ghost()`。每个按钮需要全界面唯一的非零 u32 业务事件号。用 `.show(ui)` 显示。 |

在入口用 `let mut ui = plico.Ui.new(output, snapshot)` 建立上下文，借用该值时写 `.show(&mut ui)`。函数参数和布局闭包里的 `ui` 已经是 `&mut plico.Ui`，可反复传给 `.show(ui)`。最后 `ui.finish()` 返回写入字节数，容量不足或写入失败时返回 0。文字和按钮借用 UTF-8 字节切片，所属字符串须存活到 `show` 完成。

旧版 `ui.text(...)`、`ui.button(...)`、`ui.row(...)` 等调用已移除。迁移时将控件名移到 `plico` 模块，将原来的接收者传给 `show`。如 `ui.primary(11, "+")` 改为 `plico.button(11, "+").primary().show(ui)`。迁移会改变静态调用点，旧的数值键不可复用。按字段注入的业务状态不受影响。

### 稳定标识

`WidgetKey` 标识同一父节点下的控件，Plico 用它匹配已有的 `NodeId`。按钮的 `action` 单独交给业务代码，宿主在 `commit_declaration` 阶段投递。改文案、显示值、按钮样式和事件号都不会改变控件的键。

[调用点标识](comptime.md) 取自 `show`。即使同一个工厂创建多个控件，分开的 `show` 调用也有独立的键。函数名、逻辑模块和对同一类型的 `show` 的调用序号参与计算，注释和行号不影响结果。`#[component]` 借助 `std.component.ComponentScope` 为各次静态调用建立独立作用域。改动父级、重命名定义、增删或重排同类调用时，标识可能变化。循环内的同一行代码共享一个调用点，用 `ui.keyed` 按业务主键建立作用域，不增加布局节点。

```deox
struct RowId { project: u32, row: u32 }
impl plico.WidgetKey for RowId {
    fn widget_key(&self) -> u64 { (u64(self.project) << 32u64) | u64(self.row) }
}

fn rows(ui: &mut plico.Ui) {
    for row in [7u32, 9u32] {
        ui.keyed(RowId(3, row)) [] |item| { plico.text("Item").show(item) }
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
