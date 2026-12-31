# 标准库容器

```deox
import std::collections as c;
import std::core;
import std::memory as mem;

fn main()->i32 {
    let mut counts=c::HashMap::<i32,i32>::new_in(mem::allocator());
    let id=7;
    counts.insert(id,40);
    let core::Option::Some(value)=counts.get_mut(&id) else { return 1; };
    *value+=2;
    *value
}
```

容器持有元素，元素和键必须满足 Move。不可移动值可以放进 Box。使用 `::new()` 选择系统分配器，`::new_in(a)` 让所有内部缓冲区使用同一个分配策略，`.allocator()` 查询策略。分配上限按每次分配计算。三种容器均提供 len、is_empty 和 clear。改变容器后重新获取元素引用或切片。

## HashMap 和 HashSet

- `map.insert(k,v)` 接管键和值。新增返回 None，同键更新保留原键并返回 Some(旧值)。`map.remove(&k)` 返回 Option<V>。get 和 get_mut 返回可选引用，contains_key 测试存在性。
- keys、values、values_mut 返回连续切片，相同下标对应同一条记录。删除时用最后一条记录填空，不保证迭代顺序。
- `set.insert(k)` 返回是否新增，`set.remove(&k)` 返回是否删除，contains 测试存在性，keys 返回元素切片。
- reserve 和 try_reserve 按额外元素数预留。try_reserve 失败时保留内容，部分内部缓冲区可能已经扩容。普通 insert 遇到分配失败会 trap。
- `map.try_insert(k,v)` 与 `set.try_insert(k)` 将普通插入的结果包在 `core::Result` 里。分配失败返回 `Err(mem::AllocError())`，释放传入的键和值，保留原有记录。更新已有键不分配。调用后应重新获取切片和引用。需要在失败时保留传入值，可以先调用 try_reserve。
- 键支持 i32、i64、u8、u32、usize、u64、mem::String。自定义类型实现 `c::Key`，提供 `key_hash(&self)->usize` 和 `key_eq(&self,other:&类型名)->bool`。相等键的哈希值必须相同，存入后保持稳定。当前哈希确定且无随机种子，面向可信业务数据，恶意碰撞可使查找退化。

[实现](../lib/collections.dx)参考 hashbrown 0.17.2 的控制字节和三角探测序列，保留了 [MIT 许可](../lib/LICENSE-hashbrown)。每组用一个 u64 同时比较八个标签，最多占用 7/8 的槽位。固定对齐组内已有空槽时，删除可直接标空，否则保留删除标记以延续探测。插入达到阈值时重建索引。键和值由独立 Vec 管理，避免直接访问未初始化的桶。此实现没有移植 SIMD 后端。

## VecDeque

- push_front、push_back 从两端加入。try_push_front 和 try_push_back 在分配失败时返回 false 并析构传入值。
- pop_front、pop_back 返回 Option<T>。get、get_mut 从队首按 usize 下标访问，越界 trap。try_get、try_get_mut 在越界时返回 None。
- 两个 Vec 分别保存逆序的前半段和正序的后半段。一端空时从另一端分来约一半，通常两端操作均摊 O(1)。分配失败时退回保序删除，单次 O(n)。

[完整示例](../examples/collections.dx)展示用队列处理事件、集合去重、映射更新计数。[对照测试](../crates/deox/tests/modern.rs)用相同序列驱动 Rust 和 Deox 容器。[资源测试](../tests/memory/collections.dx)覆盖全部键碰撞、堆所有者移动和分配失败。

## 惰性迭代

[std::iter](../lib/iter.dx) 用无参数的 `impl FnMut() -> core::Option<T>` 表示迭代器。每次调用取一个值，第一次返回 None 时结束。自定义闭包也能直接放入 `for`。表达式只求值一次，循环接管迭代器，支持 `.enumerate()`、`break` 和 `continue`。

```deox
let evens = iter::filter(iter::range(1, 100)) [] |n| { *n % 2 == 0 };
let squares = iter::map(evens) [] |n| { n * n };
for (i, n) in iter::take(squares, 3).enumerate() {
    io::println("{} = {}", i, n);
}
```

`range` 生成左闭右开的 i32 区间。`from_vec` 接管向量，先原地反转，再从尾部弹出，以原始顺序交付元素。提前退出会析构剩余元素。借用遍历可直接写 `for item in &values`。`filter` 的谓词借用元素，`map`、`fold` 和 `for_each` 的回调接收元素所有权。见[示例](../examples/iter.dx)和[测试](../tests/std/iter.dx)。

`find`、`any`、`all` 的谓词接收 `&T`，一旦能确定结果就停止。空输入的 `any` 为 false，`all` 为 true。`find` 返回拥有命中元素的 `Option<T>`。三个函数都接管迭代器，提前结束会析构剩余状态。

```deox
let squares = iter::map(iter::range(1, 5)) [] |x| { x * x };
let values = iter::collect_in(squares, mem::limited_allocator(1024));
assert(*values.get(3) == 16);
```

`collect` 按顺序把元素移入新 Vec，`collect_in` 可为输出指定分配器。两者在分配失败时 trap。若要处理失败，用 `try_collect` 或 `try_collect_in`，返回 `core::Result<mem::Vec<T>, mem::AllocError>`。失败会释放已收集的元素和迭代器，不会继续取值。
