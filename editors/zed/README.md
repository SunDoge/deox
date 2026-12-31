# Deox for Zed

这个开发扩展把 `.dx` 注册为 Deox，启动本地的 `deox lsp`。悬停、跳转、大纲、诊断、基础补全和文档格式化由 Deox 提供。语法高亮借用 Zed 内置的 Rust Tree-sitter 语法，Deox 特有语法的高亮可能不完整。

## 本地使用

1. 准备带 `lsp` 子命令的 Deox。在仓库根目录执行 `pixi run --locked cargo build --locked -p deox` 可以得到 `target/debug/deox`。
2. 在 Zed 命令面板执行 `zed: install dev extension`，选择本目录 `editors/zed`。Zed 通过 Rust 和 `wasm32-wasip2` 编译扩展，详见 [Zed 开发扩展说明](https://zed.dev/docs/extensions/developing-extensions)。
3. 打开 `examples/iter.dx`。确认语言显示为 Deox。在你信任的工作区启动语言服务器，悬停在 `iter::filter` 上查看签名。

默认从工作区的 PATH 查找 `deox`。如需指定开发版，把以下内容合入 Zed 设置，替换两处绝对路径。自定义二进制时同时指定 `arguments`。跳转到标准库源码需要设置 `stdDir` 指向与编译器匹配的 `lib` 目录，只查看签名可以省略 `initialization_options`。

```json
{
  "lsp": {
    "deox": {
      "binary": {
        "path": "/absolute/path/to/deox/target/debug/deox",
        "arguments": ["lsp"]
      },
      "initialization_options": {
        "stdDir": "/absolute/path/to/deox/lib"
      }
    }
  }
}
```

执行 `editor: format` 可调用与 `deox fmt` 一致的整篇格式化。服务器只返回文本编辑，由编辑器应用。其他模块从磁盘读取，修改被导入的文件后请保存并重新打开或修改入口文件。

## 开发验证

扩展有独立的 Cargo 工作区和锁文件。以下命令均从仓库根目录运行。

```sh
cargo build --manifest-path editors/zed/Cargo.toml --locked --release --target wasm32-wasip2
pixi run --locked cargo test -p deox --locked --test navigation
```
