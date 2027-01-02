# 使用 Zig CC 交叉编译

Deox 编译器在 Linux x86-64 主机上运行。Pixi 管理 LLVM 23，mise 管理 Zig 0.17.1。激活 mise 后，在项目根目录下执行以下命令即可生成静态链接的 AArch64 Linux 程序。

```sh
mise install zig
pixi install --locked
pixi run build
pixi run target/debug/deox targets
pixi run target/debug/deox build examples/owners.dx --target aarch64-linux-musl -O2 -o target/owners-arm64
pixi run llvm-readobj --file-headers target/owners-arm64
```

在 AArch64 Linux 机器上直接运行产物，或者在安装了 QEMU 用户模式模拟器的主机执行 `qemu-aarch64 target/owners-arm64`。示例返回 42。GNU 目标使用动态加载器，部署时需要兼容的 glibc 和依赖库。

## 目标

|平台|架构|Zig 名称示例|文件格式|
|---|---|---|---|
|Linux GNU|x86_64、aarch64、riscv64|`aarch64-linux-gnu`|ELF|
|Linux musl|x86_64、aarch64、riscv64|`riscv64-linux-musl`|ELF|
|Windows GNU|x86_64、aarch64|`x86_64-windows-gnu`|PE / COFF|
|macOS|x86_64、aarch64|`aarch64-macos`|Mach-O|
|WASI Preview 1|wasm32|`wasm32-wasi`|Wasm|
|浏览器和 Node.js|wasm32|`wasm32-freestanding`|Wasm|

`deox targets` 列出 Zig 和 Rust 名称的映射，两列均可传给 `--target`。原生目标使用小端 64 位 ABI，[WebAssembly](wasm.md) 使用小端 32 位 ABI。显式目标生成的 LLVM IR 包含目标三元组，C 边界按目标约定处理 bool、u8 和 i32 的扩展。

## 输出与链接

```sh
pixi run target/debug/deox build examples/owners.dx --target x86_64-windows-gnu -o target/owners.exe
pixi run target/debug/deox build examples/ffi/math.dx --target aarch64-apple-darwin --emit staticlib -o target/libdxmath.a
pixi run target/debug/deox build examples/pick.dx --target riscv64-linux-musl --emit obj -o target/pick.o
pixi run target/debug/deox build examples/ffi/math.dx --target aarch64-linux-musl --emit llvm-ir -o target/math.ll
```

- 省略目标或使用 `--target native` 时沿用主机后端。显式原生三元组使用 Zig CC 编译 LLVM IR 并链接，静态库使用 Zig ar。默认、llvm 和 auto 均走这条路径。TPDE 和运行时检查目前仅支持主机构建。
- Zig 的查找优先级为 `--zig /path/to/zig`、`DEOX_ZIG`、PATH 上的 zig。只输出 IR 或 Rust 绑定无需执行 Zig。
- Windows 默认输出 a.exe 和 deox.obj。WebAssembly 默认输出 a.wasm 和 deox.o。其他平台默认输出 a.out 和 deox.o。静态库默认输出 libdeox.a。可用 `-o` 覆盖。失败不会替换已有文件。
- `--emit cdylib` 可构建 macOS、Linux 和 Windows 动态库。使用 `--c-header api.h` 生成目标平台对应的 C 声明。macOS 主机在构建另一种 macOS 架构时用 Zig 生成目标文件，再用 Clang 链接，确保导出名单生效。其他主机交叉链接 macOS 时，Zig 0.17.1 的 Mach-O 链接器可能额外公开链接输入中的全局符号。
- `--emit obj` 可用于程序或导出库。静态库入口需要 #[export] fn 且不能含 main。`--link` 可重复传入同目标的目标文件和静态库。Rust 双向调用见 [FFI 指南](ffi.md)。
- `--cache-dir target/cross-cache` 复用源文件索引和目标文件。缓存区分目标、Zig 工具和版本、优化级别、产物种类及测试跟踪设置。带外部输入时仍执行目标链接，确保外部输入变更生效。首次链接可能需要 Zig 构建目标运行库。用 `--timings` 查看各阶段耗时。

## 验证

`pixi run cross-check` 逐个原生目标构建程序和静态库，用同目标 C 客户端链接静态库，通过 llvm-readobj 检查文件格式和架构。Linux 还会验证 `--link` 与 `--test-trace`。x86_64 直接运行，其他架构使用 PATH 上的 qemu-aarch64 和 qemu-riscv64。GNU 目标默认在 `/usr/<架构>-linux-gnu` 查找运行库，可设置 `DEOX_SYSROOT_BASE` 替换 /usr。缺少模拟器或运行库时脚本会明确报告跳过执行。Windows 和 macOS 仅检查构建、链接和产物头。
