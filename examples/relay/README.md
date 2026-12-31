# Relay

用 Deox 和 Plico 编写的桌面 HTTP 客户端。启动时只运行本地示例，不访问外网。

![Relay 在 Plico 中显示健康检查的 JSON 响应](preview.png)

## 启动

在 Deox 仓库根目录执行。已在 Linux x86-64、Plico `1560e7b7` 验证。需要 Rust、Pixi、本地 Plico 源码及可用的 Vulkan 设备或软件驱动，详见 [Plico 环境](../../spec/plico.md)。

```sh
pixi install --locked
export PLICO_DIR=/path/to/plico
pixi run relay
```

如果 Plico 位于相对 Deox 根目录的 `../../projects/plico`，可省略环境变量。首次构建会编译 Plico、wgpu 和网络依赖，后续复用 `target/relay`。

## 试用

1. 选择 **Echo payload**，修改 Body，点击 **Send**。本地示例会返回 201 和编辑后的正文。**Missing route** 可以试验 404。
2. 点击 **New request**，选择 GET、POST、PUT、PATCH、DELETE 或 HEAD。输入 HTTP 或 HTTPS 地址，在 Headers 每行填一个 `Name: value`。Settings 可选 5、15、30 或 60 秒超时。
3. 在地址栏按回车或点击 **Send**，等待期间可以点击 **Cancel**。在 Pretty、Raw 和 Headers 间切换，用 **Copy** 复制当前视图的完整文本。
4. 点击 **Save request**，命名并确认。选中已保存的请求可以更新或删除。切换请求会丢弃未保存的编辑。

**保存会将 URL、请求头和正文以明文写入磁盘。** 请勿保存密钥、令牌或 Cookie。响应不会写入请求库。默认文件为 `$XDG_DATA_HOME/deox-relay/requests.json`，未设置时使用 `~/.local/share/deox-relay/requests.json`。可用 `RELAY_FILE` 指定其他路径。请求库最多 200 条、4 MiB。文件损坏或检测到外部改动时会拒绝覆盖。

Relay 面向文本 API，单次处理一个请求，响应正文限制为 2 MiB。非 UTF-8 数据会以替换字符显示。最多对 64 KiB 的 JSON 做格式化，滚动预览最多显示 600 行、约 64 KiB。请用 Raw 和 Copy 获取完整响应文本。

## 构建和验证

```sh
pixi run relay --release --build-only
pixi run relay --capture target/relay/preview.png
pixi run relay-check
pixi run relay-check --release
```

Release 可执行文件位于 `target/relay/release/relay`。检查任务执行 Deox 严格检查和借用检查，测试离线示例、保存与重启、错误处理、本机 HTTP 收发和取消，再通过 Plico 无窗口渲染生成 `target/relay/relay.png`。测试和截图使用临时数据目录。

## 代码分工

- [main.dx](src/main.dx) 声明界面、处理操作和状态切换，通过 `std::async_http` 发送请求。
- [main.rs](src/main.rs) 用生成的 FFI 绑定连接 Plico 和 Deox，负责文本缓冲、JSON、文件、剪贴板和 Tokio 工作线程。响应到达时唤醒窗口，取消时丢弃对应任务。
- [widgets.rs](src/widgets.rs) 将应用的界面指令转换为 Plico 控件，包括单行和多行输入、滚动区域与带行号的响应预览。这些控件目前封装在应用内。
