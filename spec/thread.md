# 原生线程与同步

`std::thread` 和 `std::sync` 使用 64 位 Linux、macOS 的 pthread ABI。线程由操作系统调度，不需要异步执行器。Linux 已实测，macOS 需要目标机验证。

```deox
import std::core;
import std::thread;
import std::sync;

fn main() -> i32 {
    let q = sync::channel::<i32>();
    let tx = q.share();
    let core::Result::Ok(worker) = thread::spawn() [move tx] || {
        assert(tx.send(42) is core::Result::Ok);
        tx.close();
        0
    } else { return 1; };
    let mut handle = worker;
    assert(core::unwrap_or(q.recv(), 0) == 42);
    core::unwrap_or(handle.join(), 1)
}
```

- `spawn` 创建失败时释放捕获并返回 pthread 错误码。成功后工作线程执行闭包一次并销毁捕获。不同闭包可以返回同一种 `Thread<R>`，便于用 Vec 管理。
- `join` 第一次等待并返回 `Some(R)`，后续返回 `None`。未 join 的句柄在析构时自动等待，并释放未领取的结果。工作线程的断言失败会终止进程。
- `Mutex::<T>::new(value)` 创建非递归锁。`share()` 取得共享所有权。`lock.with() [] |v| { ... }` 在持锁期间提供可写引用。不要在回调中重入同一把锁、泄漏引用或等待依赖这把锁的线程。
- `channel::<T>()` 创建无界多生产者多消费者 FIFO。用 `share()` 创建另一个端点。`recv()` 阻塞，`try_recv()` 在暂时没有数据时也返回 None。任一端点都能调用 `close()` 唤醒所有等待者。队列中的数据可继续取出，后续发送会以 Err 退回原值。最后一个句柄销毁时释放剩余元素。
- **必须在等待消费者退出前显式关闭通道**，包括错误返回路径。通道不区分收发两端，生产者退出不会自动关闭。不要持锁 join 或把线程句柄交给它自身。工具代码可先关闭任务队列，再回收线程。
- `thread::sleep(duration)` 阻塞当前线程，`thread::yield_now()` 让出调度。Tokio 宿主请求仍然绑定原执行器，不要将它们移交给工作线程。

## 所有权边界

`Owned` 排除含引用或切片的值，包括捕获环境、容器元素和返回值。跨线程文本应使用 String。此约束无法判断裸指针是否有效、外部句柄能否跨线程、共享对象是否存在数据竞争。可用 `deox test tests/std/thread.dx --sanitize thread` 辅助检查。

`ffi::context_ptr(&mut value)` 借用稳定存储，`ffi::context_mut::<T>(ptr)` 恢复可写引用。`ffi::into_context(box)` 转移 Box 所有权，必须且只能用一次 `ffi::take_context::<T>(ptr)` 收回。两个方向都要求原类型、有效地址和独占访问。C 端只能透传这个不透明指针。线程创建失败时调用者收回闭包，创建成功时只有工作线程收回。
