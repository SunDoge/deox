# Git 包和版本锁定

Deox 使用清单中的本地名称导入包。源码不包含仓库地址，换来源时可以保留 `import ui;` 和 `ui::draw()`。项目不需要中心注册表。第一次拉取和显式更新需要在 `PATH` 中提供 Git。

## 引入一个包

在已有 `deox.toml` 的项目中，把 `REPO` 设置为实际的仓库地址。下面假定远端的 `packages/ui/deox.toml` 声明了这个包。包在仓库根目录时省略 `--subdir`。

```sh
deox add ui --git "$REPO" --tag v1.0.0 --subdir packages/ui
deox check src/main.dx
deox build src/main.dx -o demo
```

也可以直接编辑清单。示例地址仅用于展示格式。

```toml
[dependencies]
ui = { git = "https://example.org/team/widgets.git", tag = "v1.0.0", subdir = "packages/ui" }
theme = { path = "../theme" }
```

- `git` 接受 HTTPS、SSH、`git@host:path`、绝对本地路径和 `file:///` 地址。私有包复用 Git 的凭据助手或 SSH 配置。仓库地址会进入锁文件，请勿写入令牌。
- `tag`、`branch`、`rev` 至多指定一个。`rev` 要写完整提交 ID。省略选择器时取远端 HEAD。对应的命令行参数为 `--tag`、`--branch`、`--rev`。
- `subdir` 从仓库根目录开始，不能使用绝对路径或 `..`。包内的 `path` 依赖可以引用同仓库的兄弟目录，解析后必须仍在这份快照内。每个包都需要自己的 `deox.toml`，允许空清单。
- `deox add` 保留现有注释，拒绝覆盖同名依赖。当前只负责添加 Git 包。添加、预取、更新都可以用 `--manifest-path path/to/deox.toml` 指定清单，默认从当前目录向上查找。

## 用 Git 锁定标准库

默认使用编译器内置的标准库。要让下游项目独立更新标准库，可在应用根目录的 `deox.toml` 声明 Git 依赖 `std`。使用包含 `lib/deox.toml` 的提交，旧标签 `v0.1.0` 尚未包含该清单。

```toml
[dependencies]
std = { git = "https://github.com/SunDoge/deox.git", branch = "main", subdir = "lib" }
```

也可以在已有清单的项目中用下面的命令添加。两种方式选一种即可。

```sh
deox add std --git https://github.com/SunDoge/deox.git --branch main --subdir lib
deox build --locked --offline src/main.dx -o demo
deox update std
```

将 `deox.toml` 和 `deox.lock` 一起提交。新环境先执行 `deox fetch --locked`。指定分支时，已有锁文件会固定提交，运行 `deox update std` 才跟进该分支。需要固定源码版本时可以改用 `rev`。更新前请确认提交与编译器的内建类型、ABI 和运行库兼容。

整个项目只加载一份标准库，优先级依次为显式 `--std-dir`、应用根清单中的 `std`、内置快照。传递依赖的标准库选择不参与解析，常规导入不变。外部标准库保留内建操作的特殊语义，请只使用可信来源。选定的目录缺少模块会报错，不会从其他版本补齐。

## 何时解析和更新

| 命令 | 行为 |
| --- | --- |
| `deox build`、`deox check`、`deox test` | 从入口文件所属的项目出发，按启用的导入解析。首次使用新来源时补充锁文件，保留其他构建配置的记录 |
| `deox fetch` | 遍历全部声明的包及传递依赖，复用已有版本，补全并清理锁文件。无需入口文件 |
| `deox update ui` | 重新解析直接依赖 `ui` 对应的仓库和选择器，其余来源沿用已有版本 |
| `deox update` | 重新解析全部符号引用，固定的 `rev` 保持不变 |

入口项目的 `deox.lock` 统一锁定传递依赖。请将它与 `deox.toml` 一同提交。依赖包自己的锁文件不参与解析。相同 Git 地址和选择器只记录一个提交，多个包可以分别使用它的不同子目录。不同选择器可以独立更新，最终指向同一提交时复用快照。标签或分支随后移动也不会改变日常构建。固定版本无法取得时报错。

## 离线和 CI

```sh
deox fetch --locked
deox check --locked --offline src/main.dx
deox build --locked --offline src/main.dx -o demo
```

`--locked` 禁止改写锁文件，允许拉取缺少的已锁定提交。`--offline` 禁止访问 Git 远端，必须能从锁文件或完整 `rev` 确定提交且已经缓存。两者都适用于 `fetch`、`check`、`build` 和 `test`。CI 可先用 `deox fetch --locked` 核对完整依赖图。

Git 快照默认在 `$XDG_CACHE_HOME/deox/git` 或 `~/.cache/deox/git`，可通过 `DEOX_HOME` 改为 `$DEOX_HOME/git`。这份缓存跨项目共享，独立于编译产物的 `--cache-dir`。命中后直接读取源码文件，无需执行 Git。请把本地修改放进单独的工作副本并用 `path` 引用。

## 大仓库和稀疏检出

指定 `subdir` 会自动开启 [Git sparse checkout](https://git-scm.com/docs/git-read-tree)。Deox 只检出所选目录。包依赖 `../theme` 时，会在同一提交中补齐兄弟目录。共享同一仓库的多个包可以逐步扩展这棵目录树。锁定的提交相同也不代表所有目录都已下载，新增子目录后可运行 `deox fetch --locked`。

首次拉取使用浅历史和 [Git 的 `blob:none` 过滤器](https://git-scm.com/docs/git-fetch)。远端支持部分克隆时，Git 按稀疏检出范围补取文件对象。远端忽略过滤器时仍只在工作目录展开选中的包，传输量取决于服务器。仓库根包需要完整快照。目录之外的头文件或资产不会自动跟踪，需随包分发或由系统 SDK 提供。

只引入可信来源。锁文件记录 Git 提交，不提供来源认证。快照不初始化 Git 子模块，符号链接以文本形式检出。目前没有按语义版本范围求解、包发布或安装脚本。
