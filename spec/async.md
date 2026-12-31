# Deox 与 Rust 异步互操作

运行 `pixi run tokio-check`。示例使用 Tokio 的单线程运行时和 LocalSet，覆盖 Debug 与 Release。只有 [Rust 宿主](../examples/tokio/Cargo.toml) 依赖 Tokio。普通 Deox 调用继续在调用方提供的位置构造子帧，无需 Rust 运行时。

## Deox 等待子任务

异步函数和固有异步方法使用后缀 `.await`。例如 `stream.next().await` 等待下一项，`request().await?` 先等待再传播错误。调用表达式直接构造在父帧内。对已有任务使用 `let mut t = child()` 和 `t.await`，或者 `(&mut t).await`。跨越挂起点时保留同一个任务和参数，恢复时不会重新计算调用表达式。

非泛型的内部异步函数可返回拥有数据的可移动结构体和枚举，例如 `core::Result<mem::String, Error>`。引用、切片、含借用字段的对象和不可移动对象不能作为结果。手动轮询得到 true 后，Copy 结果可通过 `result(&t)` 重复读取。非 Copy 结果由 `.await` 或 `result(&mut t)` 转移一次，之后再次读取或轮询会触发 trap。丢弃已就绪但尚未取值的帧会析构结果。提前读取和轮询重入同样会触发 trap。

## 原生 select

`select` 在当前协程中并发等待多个子任务。第一个就绪的任务决定执行哪个分支，整个表达式的值就是该分支的值。

```deox
async fn race(ms:u64)->i64 {
    select {
        _ = wait_input(60000) => -1i64,
        value = wait_input(ms) => value+40,
    }
}
```

上面的 `wait_input` 见 [Tokio 示例](../examples/tokio/app.dx)。[HTTP 示例](../examples/async-http/app.dx) 使用同一客户端请求两个地址，返回先就绪的响应。错误结果也算就绪。

- 每个分支写成 `名称 = 异步调用 => 表达式`，可用 `_` 忽略结果。任务调用后省略 `.await`。各任务可以返回不同类型，分支表达式须能合并为同一类型。绑定只在自己的分支内可见。
- 所有任务按书写顺序在父帧中原地构造一次，参数求值可能有副作用。每轮从第一个任务开始轮询，遇到就绪立即停止。靠后的任务可能从未执行过函数体。循环中若前面的任务一直立即完成，后面的任务可能一直得不到执行机会。
- 有子任务调用 `yield_now()` 时，父任务会请求下一轮轮询。全部子任务等待外部唤醒时，父任务也暂停等待。子任务共享父任务的唤醒器。编译器不会为各分支创建线程、堆分配的任务或独立的执行器任务。
- 选中分支后先取出需要的结果，随后按构造的逆序销毁所有子帧，再进入分支体。未绑定的结果随帧析构。父任务在等待中取消时会析构所有仍存活的子帧。已发出的请求和外部副作用不会回滚。
- 当前分支拥有子任务，不能把已经固定在其他位置的命名任务移动进来，也不支持借用任务并在落选后继续轮询它。需要连续使用已有任务时仍可用 `task.await`。

## Rust 等待 Deox

```deox
#[export]
async fn update(ms: u64, count: i64) -> i64 {
    let snapshot = count;
    let view = &snapshot;
    yield_now();
    let step = wait_input(ms).await;
    *view + step
}
```

用 [build.rs](../examples/tokio/build.rs) 生成静态库和 Rust 绑定。Rust 包通过路径依赖 [deox-async](../crates/deox-async)，无需 proc macro。在已启用时间驱动的运行时内可以直接写 `let value = unsafe { dx::update(15, 40) }.await;`。使用独立本地任务时写 `tokio::task::spawn_local(unsafe { dx::update(15, 40) })`，等待 JoinHandle 即可。保证对应库及宿主服务在执行和析构期间有效，遵守导入函数各自的前置条件。

- 仅原生目标可用 `#[export] async fn`。入口接受标量，返回标量或单元。拒绝借用参数和泛型导出。Rust 句柄是本地 Future，不实现 Send 和 Sync。可以移动句柄，宿主为每个导出的根任务分配一块地址固定的内存，内部的 Deox 子任务仍然内嵌。
- 构造时只保存参数。第一次 poll 执行函数体，`yield_now()` 会请求下一轮轮询。`wait_for_wake()` 要求已经注册了外部唤醒，挂起后不主动排队。嵌套 await 逐层传递这个区别。手动使用 Deox 的 `poll(&mut task)` 时两者都返回 false，重新轮询由调用方安排。
- Rust 丢弃 Future 时先调用 Deox 的帧析构，再按原布局释放存储。取消会沿子任务清理仍持有的资源。已经发出的外部操作是否能取消，取决于该操作自身的 Drop 语义。不得让独立后台任务在帧释放后继续访问帧内存。

## Deox 等待 Rust

支持从 [Rust SDK](bridge.md) 自动生成异步函数和流。底层也可以直接使用下面的请求接口。

```deox
import std::task;
extern "C" fn timer_after(ms: u64) -> u64;

async fn wait_input(ms: u64) -> i64 {
    let request = task::from_host(timer_after(ms));
    task::join(request).await
}
```

```rust
#[unsafe(no_mangle)]
extern "C" fn timer_after(ms: u64) -> u64 {
    deox_async::register(async move {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
        2
    })
}
```

`register` 接收实现 `Future<Output = i64> + 'static` 的本地任务，返回唯一 u64 句柄。宿主保留固定地址的 Future。把句柄立即且仅一次交给同线程的 `task::from_host`，避免遗失、伪造或复用。复杂结果可用宿主管理的数据句柄表示。跨 C 边界的回调和析构不得 panic。

[task.dx](../lib/task.dx) 的 Request 拥有句柄，join 在当前执行器上下文中轮询，未就绪就等待唤醒，再次轮询时使用最新的 Waker。就绪和中途取消都会移除登记并丢弃 Rust Future。无效句柄或缺失轮询上下文会触发断言。示例中的 Rust 定时器完成后返回 2，加上 Deox 保存的 40 得到 42。第二个长定时器在挂起后被取消，宿主检查执行次数和析构次数。

## ABI

以 `update` 为例，生成的绑定使用四个 C 符号。跨语言只传递标量和由调用方控制的存储地址。帧布局属于编译产物，禁止跨版本复用活动帧。

| 符号 | 约定 |
| --- | --- |
| `update__deox_layout` | 写入 usize 对齐值，返回帧所需字节数。 |
| `update__deox_init` | 接收对齐后的存储地址和原参数，在其中构造帧。 |
| `update__deox_poll` | 接收帧和结果地址。u8 返回值 0 表示主动让出，1 表示就绪，2 表示等待唤醒。仅就绪时写标量结果。 |
| `update__deox_drop` | 按当前状态取消或清理，调用一次。存储由宿主释放。 |

[集成测试](../crates/deox/tests/ffi.rs) 还覆盖标量与单元、移动句柄、更新唤醒器、初次轮询前取消、登记后取消以及挂起后取消。当前没有 Deox 自带执行器，Web 目标仍可在模块内使用手动轮询。

## 把阻塞工作交给宿主

`let job = task::blocking() [base] || { base + 2i64 };` 创建一个返回 i64 的宿主请求。用 `task::join(job).await` 等待结果。宿主实现 `dx_task_blocking`，将回调和上下文交给 `deox_async::BlockingJob::from_raw`，再通过 `deox_async::register` 注册本地 Future。[Tokio 示例](../examples/tokio/host.rs) 在第一次 poll 时调用 spawn_blocking。

闭包及捕获按值传给工作线程，Deox 协程帧和注册表始终留在本地执行器。首次轮询前取消会析构捕获，不执行闭包。派发后取消只丢弃等待结果，已启动的工作可继续执行。宿主必须保持回调代码加载，捕获不能包含限于原线程使用的资源。
