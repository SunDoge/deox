# WebAssembly

在项目根目录运行 `pixi install --locked` 和 `pixi run build`。两种 wasm32 目标都使用 Zig CC。指针、`usize` 占 4 字节，切片由 4 字节指针和 4 字节元素数构成。`u64` 的大小和对齐仍为 8 字节。用 `check --target` 可按目标布局检查字面量、编译期表达式和类型大小。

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

这三种输出默认选择 `wasm32-freestanding`，也可指定 `wasm32-unknown-unknown`。模块必须有 `export fn`，不能定义 main。JS 是 ES 模块，TS 是配套的声明文件。接口修改后应重新生成三份文件。将文件放在同一 HTTP 目录，在该目录的浏览器模块中运行以下代码。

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
|`bool`、`i32`、`u8`、`usize`|boolean 或范围内的整数 number|
|`u64`|无符号 bigint|
|`&[u8]`|Uint8Array、数字数组或 UTF-8 编码前的字符串，回调收到 Uint8Array|
|切片和定长数组引用|普通数组或匹配的 Uint8Array、Int32Array、Uint32Array、BigUint64Array|
|标量引用|含 `value` 字段的对象|
|`#[repr(C)]` 结构体引用|同名字段的对象，支持嵌套结构和数组|

绑定在调用时复制借用的数据，成功返回时写回 `&mut`，最后释放临时缓冲区。参数需要满足 Deox 的独占借用约定。返回值支持标量和空返回，绑定不允许返回引用。请用可变参数传出数组和记录。跨边界使用字符串时，长度按字节计算。

`instantiate` 同时返回 `memory` 和 `instance`。直接调用 `instance.exports` 时，切片拆为地址和元素数。单线程分配器通过 `deox_alloc(bytes)` 返回 8 字节对齐的地址，失败返回 0。仅将分配所得的有效地址交给 `deox_free(ptr)` 一次。空闲块会拆分、合并和复用。线性内存按需扩容，调用后应重新获取 `memory.buffer` 的视图。发生 trap 后建议重新实例化，不能依赖 Deox 析构运行。

## 构建与验证

默认 `-O0`，可选 `-O2`、`-Os`、`-Oz`。后两档优化体积，链接 Wasm 时同时剥离调试信息。交叉构建不支持 TPDE 和 `--sanitize`，freestanding 不支持 `--test-trace`。

`pixi run wasm-check` 在 Wasmtime 中执行 WASI 示例，用 LLVM 校验 IR，在 Node.js 中测试四档优化、同步回调、整数边界、内存扩容和复用，最后用 TypeScript 严格检查绑定。
