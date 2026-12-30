# M7 原生后端

以下为主机构建规则。显式指定目标三元组时见 [Zig CC 交叉编译](cross.md)。

- BE-01 显式 --backend=llvm 使用 Clang。默认 O0 优先使用 BE-04，O2 使用 Clang。--backend=tpde 把相同的 LLVM 模块交给 tpde-llc。--backend=auto 优先 TPDE，工具不存在或目标、指令不支持时报告具体原因并整模块回退 LLVM。严格模式失败时不替换原有产物。目标为 x86-64 Linux ELF。TPDE 使用固定源码提交，见 scripts/build-tpde.sh。
- BE-02 使用 TPDE 前先运行 LLVM verifier，非法 IR 一律失败。-O2 模式使用 opt 的 default<O2> 流水线，-O0 使用原 IR。TPDE 仅生成目标文件，直接链接或交给 Clang 驱动链接。链接失败不回退。
- BE-03 不为可写引用生成 noalias，不引入未经证明的对齐和 assume。未支持的属性必须报错。后端不得改变求值、移动和析构语义。

测试见 crates/deox/tests/backend.rs、crates/deox/src/backend.rs 和 scripts/compare.py。


- BE-04 在 x86-64 Linux 的固定 Pixi 环境，build.rs 用主机 C 编译器和 Pixi LLVM 23 静态库生成独立 deox-llc。默认原生 -O0 的可执行文件、单元测试、obj 和 staticlib 共用这个后端。驱动把所有未命中的 IR 放入一个批次，worker 按工作量使用至多 12 个线程，每个线程复用自己的目标机器，每个单元使用独立 LLVM 上下文。所有单元验证并生成 PIC 目标文件后，才按输入顺序返回 ELF。主机缺少开发库或工具不可用时回到 Clang。已执行的 LLVM 验证或代码生成失败会中止构建。
- BE-05 原生构建和 CLI 的 --emit=llvm-ir 在 Move、Drop 和 MIR 验证后做有预算的常量折叠和可达性筛选。显式保留析构钩子和协程入口。直线函数的标量、引用、切片和可移动记录临时值可以直接生成 SSA。需要地址或按字段投影的局部保留栈槽，数组、堆操作、原地构造、协程帧和运行时生命周期检查仍走原有存储路径。仅将 Copy 参数和常量组合成小型 Copy 记录的简单工厂调用可直接展开成 MIR 记录构造，实参按原顺序各求值一次。遇到循环回边、未知调用、可能失败的算术或副作用时不求值该路径。--emit=mir 和库接口 compile 仍保留优化前的诊断视图，Sources::llvm_ir 提供实际构建使用的 IR。
