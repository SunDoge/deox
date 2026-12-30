# 可选内存诊断

Deox 不承诺完整内存安全。默认构建保留初始化、Move、Drop、不可移动类型、索引和切片边界等已有规则。默认构建不运行额外借用分析，不生成代际句柄、元数据表或 Sanitizer 调用。

## 使用

在 Pixi 环境中构建编译器后可运行以下命令。

```sh
target/debug/deox check examples/image.dx --borrow --strict
target/debug/deox build examples/owners.dx --sanitize=all -o target/owners
target/owners
echo $?  # 42
```

`check --borrow` 在已有 W0301–W0303 检查之外，跟踪同一局部存储的直接借用。出现可写借用冲突后，后续使用旧引用会报告 W0304。支持区分不相交的第一层字段。检查在函数内进行，分支合并、深层投影和调用结果可能产生误报或漏报。只有加上 `--strict` 才会因警告返回失败。这些诊断不改变 &mut 的语言语义，也不授权 LLVM 作 noalias 假设。

| build 参数 | 作用 |
| --- | --- |
| --sanitize=lifetime | 代际句柄、作用域结束、移动、分配释放、扩容、移除、空指针和对齐诊断 |
| --sanitize=borrow | lifetime 加直接借用冲突诊断 |
| --sanitize=address | LLVM AddressSanitizer，检查实际内存访问 |
| --sanitize=leak | 独立 LeakSanitizer，检查退出时的泄漏 |
| --sanitize=all | lifetime 与 ASan 组合，Linux 默认启用 ASan 集成泄漏检查，可设置 ASAN_OPTIONS=detect_leaks=1 |
| --sanitize=undefined | lifetime 加 C 运行库 UBSan。Deox IR 仅有上述显式检查，没有完整 UBSan 覆盖 |
| --sanitize=memory | LLVM MemorySanitizer，诊断未初始化值传播。依赖也需要相应插桩 |
| --sanitize=thread | LLVM ThreadSanitizer，检测执行到的并发访问冲突 |

每次选择一个模式。all 是推荐的组合，单独选择 borrow 可启用实验性别名规则。MSan、TSan 各自独立运行。使用 LLVM 可执行文件构建，支持 -O0、-O2、--test-trace 和 --link。插桩构建通过 Clang 编译链接，绕开普通对象和可执行文件缓存，依赖当前工具链的 compiler-rt。预编译的外部库不会自动插桩。

## 例子

```deox
import std.memory as mem
fn main()->i32 {
    let mut v=vec::<i32>()
    (&mut v).push(42)
    let r=(&v).get(usize(0))
    (&mut v).reserve(usize(100))
    *r
}
```

使用 `--sanitize=lifetime` 时，成功扩容使原借用失效，即使 realloc 复用地址。最后的读取将输出 R0303 和借用、访问位置并以 86 退出。无须增长或分配失败时旧借用仍有效。容器方法创建的借用可能定位到 memory.dx 内部。

| 错误 | 含义 |
| --- | --- |
| R0300 | 代际已失效，详细记录已被覆盖 |
| R0301 | 存储生命周期结束 |
| R0302 | 被借用槽位的值已移动 |
| R0303 | 缓冲区成功重新分配 |
| R0304 | 元素已移除或内容已清空 |
| R0305 | 旧借用与后续直接借用冲突 |
| R0306 | 堆存储已释放 |
| R0307 | 非空访问使用了空指针或未对齐指针 |

## 实现和限制

生命周期构建在 MIR 析构展开时保留 End 事件，后端只对可能被取址的槽位和协程帧生成失效调用。内部引用使用 64 位句柄，最高位区分 Linux x86-64 用户态原始地址，其余位存放代际和表索引。切片长度保持不变。句柄可随结构体、函数参数和协程帧传递，实际访问时校验代际并取出地址。释放后元数据槽位可以重新使用。最近 256 次失效保留诊断详情，历史淘汰不影响代际校验。

- 栈上对象移动使槽位借用失效，移动 Box 等堆句柄保留指向堆内容的引用。pop 和 clear 使重叠视图失效。取消协程沿现有析构路径清理资源。
- borrow 对重叠的独立根借用采用后来的冲突借用使旧句柄失效的规则。共享借用可共存。间接重借用、容器内部别名和任务帧不做完整独占性推导。
- 该表用于单线程诊断。借用和失效操作线性扫描表，解引用按索引查询。大量不同地址的长寿命借用可能明显增加时间和内存消耗。多线程程序应单独使用 thread。
- 通过 C ABI 时传递原始地址。外部代码保留地址、释放内存、返回悬垂引用或修改对象的行为无法靠代际表完整追踪。空切片、未接入失效事件的自定义分配器和 Arena 重置也不保证检测。检查只覆盖实际执行到的路径。

## 性能记录

Linux x86-64，Pixi LLVM 23.1.7，release 编译器。测试向 Vec 写入 100000 个 i32，随后通过切片求和并校验结果。每次启动新进程，不使用增量缓存。预热一次，编译取 7 次中位数，运行取 11 次中位数，均含进程启动。基线为 9efd9f5。

| 模式 | O0 编译 ms | O0 运行 ms | O2 编译 ms | O2 运行 ms |
| --- | ---: | ---: | ---: | ---: |
| 改动前 | 14.046 | 1.343 | 40.562 | 0.711 |
| 普通构建 | 13.072 | 1.373 | 39.088 | 0.673 |
| address | 143.745 | 7.847 | 171.974 | 7.829 |
| lifetime | 72.265 | 2.402 | 102.968 | 1.371 |
| all | 170.270 | 9.504 | 237.030 | 9.698 |

该样例普通构建的 LLVM IR 在改动前后逐字节相同。短程序运行时间容易受启动和调度影响，表中小幅差异不能证明普遍提速或变慢。用 `pixi run cargo build --release` 和 `pixi run python3 scripts/sanitize-bench.py` 复测，可传 `--before PATH` 加入旧编译器并断言 IR 一致。用 `pixi run memory-check` 在两种优化级别下运行组合检查。
