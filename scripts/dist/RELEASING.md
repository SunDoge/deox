# 发布 Deox

工作区的版本来自根目录 [Cargo.toml](../../Cargo.toml) 的 `workspace.package.version`。[release-plz.toml](../../release-plz.toml) 启用 [Git 标签模式](https://release-plz.dev/docs/config#the-git_only-field)，以 `v<版本>` 为基准。只有 `deox` 负责打标签、维护[更新日志](../../CHANGELOG.md)和创建 GitHub Release 草稿。所有 crate 保持私有，无需 crates.io 凭据。

## 日常发布

仓库需要在 Settings → Actions → General → Workflow permissions 中[允许 GitHub Actions 创建 PR](https://release-plz.dev/docs/github/quickstart)。工作流使用仓库的 `GITHUB_TOKEN`。

1. 每次推送到 `main` 时，[release-plz](../../.github/workflows/release-plz.yml) 先检查是否合并了发布 PR。普通推送会根据 Git 标签和 Conventional Commits 创建或更新发布 PR。`release_always = false` 让普通提交不会直接触发发布。
2. 审核版本号、更新日志、根锁文件和 Bridge、Plico、Tokio 示例的独立锁文件。**合并发布 PR 即授权自动公开发布**。
3. CI 创建 Git 标签和 Release 草稿，从标签指向的提交测试和打包。若标签指向合并提交的第二个父提交，工作流会先确认两者的文件树完全相同。
4. CI 上传源码包、Linux x86-64 安装包、对应的 SHA-256 文件、`release.json` 和 `SHA256SUMS`。重新下载并逐一比对文件、复核摘要和标签后，CI 自动公开草稿并设为 Latest。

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
