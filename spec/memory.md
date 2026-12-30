# 堆存储与原地初始化

`import std::memory as mem;` 引入 [Deox 库](../lib/memory.dx)。在 Linux x86-64 上，元素的大小和对齐遵循 LLVM 目标布局，运行时使用 libc 的 calloc、realloc、free。没有全局可变的默认分配器。库中的 `#[storage]` 标记编译器识别的私有布局。用户不能通过结构体构造器伪造其中的地址，也不能为这些所有者实现 Copy 或替换析构器。

## 分配器

Allocator 是可复制的分配策略。allocator() 选择系统分配器。limited_allocator(n) 要求 n 是正 usize，限制每一笔分配的字节数。它不统计多个容器的总内存用量。两者都使用系统释放函数。当前没有用户自定义分配回调和超对齐请求。

```deox
let a = mem::limited_allocator(usize(64));
let mut numbers = mem::vec_in::<i32>(a);
let mut label = mem::string_in(a);
let answer = mem::box_in(a, 42);
```

- a.allocate(n) 返回 Option<Allocation>。成功的区域清零，长度为 n。零长请求使用至少一个物理字节，但没有可访问的元素。超限、超出有符号地址范围或系统分配失败返回 None。
- block.bytes() 与 block.bytes_mut() 提供有边界的字节切片。a.deallocate(block) 消耗所有权，也可由作用域结束自动释放。
- Vec 和 String 保存策略的副本。v.allocator() 读回策略。移动容器不会改变扩容策略。Box 一次分配后不再扩容，句柄只含一个指针。

## 构造和析构

```deox
#[immovable]
struct Entry { n: i32 }

fn make(n: i32) -> Entry { Entry(n) }

fn read(a: mem::Allocator) -> i32 {
    let x = mem::init() [] || { make(20) };
    let y = mem::box_init_in(a) [] || { make(22) };
    x.n + y.get().n
}
```

- init 直接使用调用处的结果槽。boxed(value) 使用默认分配器。box_in(a, value) 或 box_init_in(a) [] || { ... } 先分配，随后在目标槽初始化。初始化表达式可以是构造器或返回不可移动值的函数。已命名的不可移动对象不能移入 Box。
- try_box_in(a, value) 和 try_box_init_in(a) [] || { ... } 返回 Option<Box<T>>。捕获列表在调用前求值。分配失败时跳过闭包体，闭包拥有的捕获仍正常析构。初始化成功才把原始分配的所有权交给 Box。中途通过 ?、return 或取消退出时，清理已初始化的资源并释放原始分配，不调用未完成对象的析构器。
- Box<T> 可以移动。b.get() 和 b.get_mut() 分别返回 &T、&mut T。析构时先销毁对象再释放存储。可以用 Vec<Box<T>> 存放不可移动的 T。[协程示例](../tests/memory/task.dx) 在两次轮询之间移动 Box 并扩容队列。

## Vec 与 String

- vec::<T>() 或 vec_in::<T>(a) 创建空向量，T 必须满足 Move。空向量不分配。len() 和 v.capacity() 的单位为元素。reserve(extra) 保证至少还能容纳 extra 个元素。扩容前检查长度、步幅和字节上限，优先按两倍容量增长，必要时收缩到分配策略允许的上限。
- 声明 `let mut v` 后可以直接调用 `v.push(x)`、try_push、pop、truncate、clear、reserve、try_reserve。编译器按接收者签名自动借用。pop 将最后一个元素的所有权作为 Option<T> 返回。缩短、清空或销毁时，仍持有的元素从尾到头析构。清空保留容量。
- `v.replace(i,x)` 返回原值。`v.remove(i)` 保持顺序，后续元素左移。`v.swap_remove(i)` 用尾元素补位，常数时间删除。三者均检查下标并转移原值所有权。`v.reverse()` 原地反转。操作后需要重新获取受影响位置的引用。
- try_reserve 和 try_push 返回 bool。分配失败不修改指针、长度、容量或原有元素。try_push 按值接收新元素，失败时会销毁该元素。需要保留元素时应先 try_reserve，再 push。
- `v.insert(i,x)` 在下标 i 前插入元素，允许 i 等于长度。后续元素右移，开销为 O(n)。`try_insert` 在下标无效或分配失败时返回 false，释放传入值并保留原内容。
- 对 Copy 元素，`v.extend_from_slice(items)` 一次预留并批量复制，支持追加自身子切片。`try_extend_from_slice` 在容量不足且扩容失败时返回 false，保留原内容。旧切片在扩容后仍然失效。
- v.get(i) 和 v.get_mut(i) 返回元素引用，越界 trap。try_get 和 try_get_mut 返回可选引用，越界为 None。as_slice 和 as_mut_slice 只暴露已经初始化的部分。显式索引参数 i 为 usize。
- 双引号字面量是静态只读 &[u8]，支持 UTF-8 以及 `\\`、`\"`、`\n`、`\r`、`\t`、`\0`。string(bytes) 复制有效 UTF-8，string_in(a) 创建空字符串，try_string_in(a, bytes) 返回 Option<String>。长度和容量按字节计算，可以包含零字节，不保证以零结尾。
- String 支持 is_empty、as_bytes、push_str、try_push_str、reserve、try_reserve 和 clear。追加前检查 UTF-8，包括代理码点、过长编码和截断序列。支持追加自己的字节切片。try_push_str 对非法输入或分配失败返回 false，保留原值。
- 没有错误返回值的分配和追加接口遇到失败时 trap，不展开调用栈。需要恢复时用对应的 try 接口。

## 引用失效

堆上的地址在直接转移所有权时保持稳定，原句柄本身的地址不受此保证。释放、覆盖所有者或容器重新分配会使相关旧视图失效。移除元素后其引用立即失效。对可能增长的调用，建议在调用后重新获取视图。check 对直接句柄移动跟踪堆视图，对可能修改容器的调用保守报告 W0303。它不覆盖所有别名、嵌套所有权或跨函数行为，不能保证完整内存安全。

## 验证

`pixi run verify` 运行回归测试并验证 LLVM IR。`pixi run memory-check` 在 -O0 和 -O2 下为 [内存用例](../tests/memory) 插入 AddressSanitizer 检查并启用泄漏检测。[运行时检查回归测试](../crates/deox/tests/sanitizers.rs) 另用独立插桩子进程验证失效报告，详见[可选诊断](sanitizers.md)。
