# 发布 Deox

工作区的版本来自根目录 [Cargo.toml](../../Cargo.toml) 的 `workspace.package.version`。[release-plz.toml](../../release-plz.toml) 启用 [Git 标签模式](https://release-plz.dev/docs/config#the-git_only-field)，以 `v<版本>` 为基准。只有 `deox` 负责打标签、维护[更新日志](../../CHANGELOG.md)和创建 GitHub Release 草稿。所有 crate 保持私有，无需 crates.io 凭据。

## 日常发布

仓库需要在 Settings → Actions → General → Workflow permissions 中[允许 GitHub Actions 创建 PR](https://release-plz.dev/docs/github/quickstart)。工作流使用仓库的 `GITHUB_TOKEN`。

1. 每次推送到 `main` 时，[release-plz](../../.github/workflows/release-plz.yml) 先检查是否合并了发布 PR。普通推送会根据 Git 标签和 Conventional Commits 创建或更新发布 PR。`release_always = false` 让普通提交不会直接触发发布。
2. 审核版本号、更新日志、根锁文件和 Bridge、Plico、Tokio 示例的独立锁文件。**合并发布 PR 即授权自动公开发布**。
3. CI 创建 Git 标签和 Release 草稿，从标签指向的提交测试和打包。若标签指向合并提交的第二个父提交，工作流会先确认两者的文件树完全相同。
4. Linux x86-64 任务通过 Pixi 构建带 LLVM worker 的发行包，同时四个 Linux 任务用 cargo-zigbuild 交叉编译 Linux ARM64、macOS ARM64、macOS x86-64 和 Windows x86-64。Linux ARM64 和 Windows 包在目标系统验证两个 CLI 并编译运行 Hello。两个 macOS 包在 Linux 上检查 Mach-O 架构和动态依赖，发布无需等待 macOS runner。
5. 所有任务成功后，发布任务核对提交、版本、文件清单和摘要。CI 上传源码包、五个安装包、对应的 SHA-256 文件、`release.json` 和 `SHA256SUMS`。重新下载并逐一比对文件、复核摘要和标签后，CI 自动公开草稿并设为 Latest。

## 首发 0.1.0 和失败重试

仓库已包含首发版本号和中文更新日志。如果没有生成首发 PR，在 GitHub Actions 的 release-plz 工作流中选择 Run workflow，分支选 `main`，版本填 `0.1.0`（不带 `v`）。**手动运行也会自动公开发布**。首次创建标签时，工作流只在临时配置中开启 `release_always`。

打包或上传失败时，草稿保持未公开，Git 标签仍可见。优先在原工作流运行中重试失败的任务。如果 `main` 仍是对应提交，也可以手动输入同一版本重试。工作流只覆盖匹配的草稿附件，拒绝覆盖公开版本、缺少草稿的已有标签或其他提交的标签。

## 本地验证

从包含完整 Git 历史和标签的干净工作区运行。Pixi 的 `release` 环境锁定了和 CI 相同的 release-plz 版本。以下命令只修改工作区，不会推送、打标签或创建 PR。

```sh
pixi run --locked release-update
git diff --stat
git diff -- Cargo.toml CHANGELOG.md
```

只需检查版本时运行 `python3 -B scripts/dist/versions.py`，需要 Python 3.11 或更高版本。如果手工调整了版本并已更新根锁文件和日志，可以加 `--sync` 同步独立示例。该操作仅改写本地 workspace 依赖的版本，无需下载 Plico。

准备好 Rust、Pixi、Anvix 0.5.0、系统 Clang 和 ld.lld 后，从已提交的版本构建源码包和安装包。

```sh
tag=$(python3 -B scripts/dist/versions.py)
pixi run --locked release-check
(cd "target/dist/$tag" && sha256sum -c SHA256SUMS)
```

`release-check` 使用 `git archive` 创建源码快照，在独立目录里构建并执行工作区、标准库和解压后的编译器测试。请保留 Pixi 包缓存，其中含有随安装包分发的第三方许可证。

## 本地复测交叉包

从 Linux x86-64 构建。需要 Rust 目标、Zig 0.17.1、cargo-zigbuild 0.24.1、Anvix 0.5.0、file 和 LLVM 工具。保持 git 工作区与 HEAD 一致。以 Linux ARM64 为例。

```sh
rustup target add aarch64-unknown-linux-gnu
python3 -B scripts/dist/cross.py package aarch64-unknown-linux-gnu
```

如需在 macOS 等目标系统上验证运行结果，在该系统上检出相同提交，复制压缩包和同名的 .sha256 到 target/dist，安装 Clang 和 Python 3.13，然后运行以下命令。

```sh
python3 -B scripts/dist/cross.py smoke aarch64-unknown-linux-gnu target/dist
```

将四个交叉包和各自的 .sha256 与同一提交的 release-check 输出放在一起，在 Linux 上执行 `python3 -B scripts/dist/cross.py assemble "target/dist/$tag"` 生成总清单。release.json 的 hosts 列出所有平台，原 host 和 tools 仍描述原生 Linux 任务。Wasm 组件不随包发布。
