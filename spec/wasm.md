# WebAssembly

在项目根目录运行 `pixi install --locked` 和 `pixi run build`。两种 wasm32 目标默认在匹配的 Pixi 环境中直接使用 LLVM 23 和 LLD。指针、`usize` 占 4 字节，切片由 4 字节指针和 4 字节元素数构成。`i64`、`u64`、`f64` 的大小和对齐仍为 8 字节。用 `check --target` 可按目标布局检查字面量、编译期表达式和类型大小。

## WASI Preview 1

```sh
pixi run target/debug/deox check examples/wasm/wasi.dx --target wasm32-wasip1
pixi run target/debug/deox build examples/wasm/wasi.dx --target wasm32-wasi -Os -o target/wasi.wasm
pixi run python tests/wasm/wasi.py target/wasi.wasm
```

`wasm32-wasi` 与 `wasm32-wasip1` 等价。程序定义 `fn main() -> i32`，由 WASI 的 `_start` 启动，使用 WASI libc。此示例验证容器布局和 64 位元素，正常退出码为 42。测试脚本使用 Pixi 中的 Wasmtime Python 包。

## 浏览器和 Node.js

```sh
pixi run target/debug/deox build examples/wasm/web.dx --emit wasm -Oz -o target/web.wasm
pixi run target/debug/deox build examples/wasm/web.dx --emit js -o target/web.mjs
pixi run target/debug/deox build examples/wasm/web.dx --emit ts -o target/web.d.mts
```

这三种输出默认选择 `wasm32-freestanding`，也可指定 `wasm32-unknown-unknown`。模块必须有 `#[export] fn`，不能定义 main。JS 是 ES 模块，TS 是配套的声明文件。接口修改后应重新生成三份文件。将文件放在同一 HTTP 目录，在该目录的浏览器模块中运行以下代码。

```js
import { instantiate } from './web.mjs';

const { exports: api } = await instantiate(await fetch('./web.wasm'), {
    report(bytes) {
        console.log(new TextDecoder().decode(bytes));
        return bytes.length;
    }
});
console.log(api.add(40, 2));      // 42
console.log(api.greet('世界'));  // 打印 Hello, 世界，返回 13 个 UTF-8 字节
const values = new Int32Array([1, -3, 21]);
api.scale(values, 2);
console.log(values);             // [2, -6, 42]
```

Node.js 可把第一个参数替换成 `readFileSync(new URL('./web.wasm', import.meta.url))`，从 `node:fs` 导入 `readFileSync`。也可传入已编译的 `WebAssembly.Module`。第二个参数按名称提供同步 JS 函数，对应 Deox 的 `extern "C" fn` 和 Wasm 的 `env` 导入。无导入时可省略。

## 参数与生命周期

|Deox|JS|
|---|---|
|`bool`、`i32`、`u32`、`u8`、`usize`|boolean 或范围内的整数 number|
|`i64`、`u64`|有符号或无符号 bigint|
|`f32`、`f64`|number，包含 NaN 和无穷|
|`&[u8]`|Uint8Array、数字数组或 UTF-8 编码前的字符串，回调收到 Uint8Array|
|切片和定长数组引用|普通数组或匹配的 Uint8Array、Int32Array、Uint32Array、BigUint64Array|
|标量引用|含 `value` 字段的对象|
|`#[repr(C)]` 结构体引用|同名字段的对象，支持嵌套结构和数组|

绑定在调用时复制借用的数据，成功返回时写回 `&mut`，最后释放临时缓冲区。参数需要满足 Deox 的独占借用约定。返回值支持标量和空返回，绑定不允许返回引用。请用可变参数传出数组和记录。跨边界使用字符串时，长度按字节计算。

`instantiate` 同时返回 `memory` 和 `instance`。直接调用 `instance.exports` 时，切片拆为地址和元素数。单线程分配器通过 `deox_alloc(bytes)` 返回 8 字节对齐的地址，失败返回 0。仅将分配所得的有效地址交给 `deox_free(ptr)` 一次。空闲块会拆分、合并和复用。线性内存按需扩容，调用后应重新获取 `memory.buffer` 的视图。发生 trap 后建议重新实例化，不能依赖 Deox 析构运行。

## 构建与验证

默认 `-O0`，可选 `-O2`、`-Os`、`-Oz`。后两档优化体积，链接 Wasm 时同时剥离调试信息。交叉构建不支持 TPDE 和 `--sanitize`，freestanding 不支持 `--test-trace`。

直接 LLVM 后端在 `-O0` 下只运行 `mem2reg` 和 `simplifycfg`，把不需要地址的局部变量提升到 SSA，合并多余分支，再用 LLVM 的无优化代码生成。这样可减少线性内存访问、目标文件大小和开发宿主加载模块的时间。优化档仍用原来的 O2 流程。

`pixi run wasm-check` 在 Wasmtime 中执行 WASI 示例，用 LLVM 校验 IR，在 Node.js 中测试四档优化、同步回调、整数边界、内存扩容和复用，最后用 TypeScript 严格检查绑定。

## 可选组件

Linux x86-64 发行包只附带原生后端。编译 Wasm 时，驱动先查找安装目录下同版本的组件，找不到时使用 Zig。安装 Zig 后无需再构建组件。显式指定 `--zig` 或 `DEOX_ZIG` 会优先使用指定的 Zig。目标检查、JS 和 TS 绑定生成不依赖 Wasm 后端。

要为解压后的发行包安装直接 LLVM/LLD 后端，在对应版本的 Deox 源码目录执行以下命令。将 `prefix` 改为实际安装目录。

```sh
prefix=/path/to/deox
version=$(cat "$prefix/VERSION")
pixi run --locked package-wasm
mkdir -p "$prefix/libexec/deox/wasm"
cp -a "target/components/wasm/$version" "$prefix/libexec/deox/wasm/"
"$prefix/bin/deox" build examples/wasm/web.dx --emit wasm --timings -o target/web.wasm
```

组件只保存在本地，不进入发布附件。删除对应版本的组件目录即可恢复 Zig 回退路径。直接在 Pixi 开发环境下使用源码构建的编译器无需额外安装。

## 编译速度和回退

构建开发版 Deox 时，宿主机 C++17 编译器将 LLVM 和 LLD 静态链接到独立的 `deox-wasm` 工具中。本机该工具约 141 MiB。Clang 预编译 Web 分配器，Zig 准备 WASI 启动文件和运行库。首次构建编译器可能需要额外数秒。常规构建的代码生成和链接在同一次工具调用中完成，`--timings` 显示 `LLVM wasm + LLD`。

```sh
pixi run target/release/deox build examples/wasm/web.dx --emit wasm --cache-dir target/web-cache --timings -o target/web.wasm
pixi run wasm-bench
```

`--cache-dir` 启用模块缓存。无外部输入的直接链接可复用整个 Wasm 文件。缓存区分源码、目标、产物类型、优化等级、后端工具和运行库文件身份。带 `--link` 时只复用目标文件并重新链接。修改代码导致 IR 改变时重新生成整个模块。

指定 `--zig` 或 `DEOX_ZIG` 可强制使用原来的 Zig CC 路径。工具缺失或环境不匹配时也使用这条路径。WASI 带外部输入、测试跟踪、自定义 `ZIG_LIB_DIR` 或缺少预编译运行库时由 Zig 链接。静态库仍由 Zig ar 归档。

### 实测

Intel Core Ultra 9 285K，Linux x86-64。使用 `419ac6c` 和本次改动的 Release 编译器，交替运行 9 轮，取独立进程墙钟时间中位数，单位毫秒。使用 `examples/owners.dx`，Web 将入口换为导出函数。每组预热一次，完整编译关闭 Deox 缓存，改动测试每轮替换一次构造参数。保留 Zig 工具链缓存，计时不包括 Cargo、Pixi 或运行产物。

|目标|优化|完整编译 前 → 后|无修改 前 → 后|修改后 前 → 后|
|---|---|---:|---:|---:|
|WASI|O0|127.17 → 34.58|86.37 → 5.07|130.77 → 36.81|
|WASI|O2|141.47 → 48.93|84.29 → 5.20|138.72 → 49.76|
|WASI|Oz|103.79 → 36.21|60.55 → 1.39|118.30 → 36.43|
|Web|O0|106.53 → 17.37|79.86 → 1.41|120.18 → 17.47|
|Web|O2|147.05 → 27.70|109.76 → 1.35|166.98 → 26.77|
|Web|Oz|124.29 → 25.82|87.97 → 1.31|136.56 → 25.45|

默认 `pixi run wasm-bench` 对比当前编译器的 Zig 和直接后端。设置 `DEOX_BASELINE` 为旧版可执行文件路径可复现跨版本对比。
