# 发布 Deox

工作区的版本来自根目录 [Cargo.toml](../../Cargo.toml) 的 `workspace.package.version`。[release-plz.toml](../../release-plz.toml) 启用 [Git 标签模式](https://release-plz.dev/docs/config#the-git_only-field)，以 `v<版本>` 为基准。只有 `deox` 负责打标签、维护[更新日志](../../CHANGELOG.md)和创建 GitHub Release 草稿。所有 crate 保持私有，无需 crates.io 凭据。

## 自动规划版本

每次推送到 `main` 都会运行 [release-plz release-pr](https://release-plz.dev/docs/usage/release-pr)，由它根据 Git 标签、现有版本和 Conventional Commits 判断是否需要创建或更新发布 PR。工作流使用仓库的 `GITHUB_TOKEN`，请先在 Settings → Actions → General → Workflow permissions 中[允许 GitHub Actions 创建 PR](https://release-plz.dev/docs/github/quickstart)。

## 首发 0.1.0

1. 将已审核的发布提交合入 `main`。仓库已包含首发版本号和中文更新日志。如果 release-plz 没有生成差异，可以直接准备首发草稿。
2. 在 GitHub Actions 里选择 [release-plz](../../.github/workflows/release-plz.yml)，手动运行工作流，分支选 `main`，版本填 `0.1.0`。这一步会在远端创建可见的 Git 标签，GitHub Release 保持草稿状态。
3. 核对草稿中的版本说明、源码包、Linux x86-64 安装包、对应的 SHA-256 文件、`release.json` 和 `SHA256SUMS`。把附件下载到同一目录，运行 `sha256sum -c SHA256SUMS`，确认清单中的 `revision` 对应标签指向的提交。审核通过后再手动发布草稿。

工作流会先执行本地发布检查。遇到合并提交时，[release-plz 可能选择 PR 的最后一个提交](https://release-plz.dev/docs/usage/release)。若提交不同，工作流先对比两棵文件树，内容相同才会从实际标签重新打包。附件上传失败时，可以重新运行同一工作流，重新校验并替换该草稿的附件。已公开的发布、内容不同的标签以及缺失草稿的旧标签都会阻止覆盖。

## 后续升版

合并前检查版本、变更记录和锁文件。SDK 示例使用独立工作区，工作流会向同一个发布分支追加一次提交，同步 Bridge、Plico、Tokio 的本地依赖版本。合并后手动运行上述发布工作流，输入新版本号。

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
