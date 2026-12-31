# std::net

[网络库](../lib/net.dx) 使用 Deox 实现，通过 libc 调用 Linux 套接字和系统解析器。它提供同步 TCP、UDP 和主机名解析。程序无需额外的 Rust 宿主。当前只支持 Linux 目标，其他平台调用创建套接字或查询主机的接口时会触发编译期断言。HTTP、TLS 和异步执行器适配不在本模块内。

## TCP

[回显服务](../examples/net.dx) 绑定到 IPv4 回环地址，打印系统分配的端口。它接收一个客户端，读到写端关闭后回传数据，上限 64 KiB。读写分别有 5 秒的单次操作超时。

```sh
pixi run target/release/deox build examples/net.dx -o target/echo
target/echo
```

下面的客户端函数接收服务端打印的端口。先关闭写端，让对端能读到 EOF，再读回三个字节。

```deox
import std::core;
import std::io;
import std::net;
import std::time;

fn round_trip(port:u16)->core::Result<(),io::Error> {
    let addr=net::SocketAddr::localhost(port);
    let budget=time::Duration::from_secs(2);
    let mut stream=net::TcpStream::connect_timeout(addr,budget)?;
    stream.set_read_timeout(core::Option::Some(budget))?;
    stream.set_write_timeout(core::Option::Some(budget))?;
    stream.write_all("abc")?;
    stream.shutdown(net::Shutdown::Write())?;
    let mut reply=[0u8;3];
    stream.read_exact(&mut reply[0..3])?;
    assert(reply[0]==97 && reply[1]==98 && reply[2]==99);
    core::Result::Ok(())
}
```

- `TcpListener::bind(addr)` 创建监听器。传入端口 0 后，用 `local_addr()?.port()` 取实际端口。`accept()` 返回拥有连接的 `TcpStream`，用 `peer_addr()` 获取对端。Linux 上接收的新连接默认阻塞，即使监听器设置了非阻塞。
- `TcpStream::connect(addr)` 使用系统连接超时。`connect_timeout(addr,d)` 用非阻塞连接、单调时钟、`poll` 和 `SO_ERROR` 等待单个地址，成功时恢复阻塞模式。超时为零会返回 `InvalidInput`。可通过 `set_nodelay(true)` 关闭 Nagle 算法。
- `read` 和 `write` 各执行一次传输，可能短读或短写。读入非空缓冲区时，0 表示 EOF。流实现了 [io::Read 和 io::Write](text-io.md)，可以用 `io::copy`、`io::read_to_end_limited` 等函数。写入使用 `MSG_NOSIGNAL`，对端断开后可处理写错误。`shutdown` 接受 `Shutdown::Read`、`Write` 或 `Both`。

## 地址和主机名

`SocketAddr::v4(ip,port)` 接收四个按网络顺序排列的字节。`v6(ip,port,scope)` 接收十六个字节和接口作用域编号。端口使用主机字节序的 u16。回环构造器为 `localhost(port)` 和 `localhost_v6(port)`。用 `is_ipv4()`、`is_ipv6()`、`port()`、`scope_id()` 和借用字节切片 `ip()` 检查地址。

`lookup_host(host,port)` 使用系统的 `getaddrinfo`，按返回顺序复制地址到 `Vec<SocketAddr>`。主机与端口分开传，IPv6 文本不加方括号。空主机名和内部零字节会返回 `InvalidInput`。`lookup_host_in(allocator,host,port)` 指定输入 C 字符串和结果向量的分配器，系统解析器管理自己的临时列表。

`TcpStream::connect_host(host,port)` 依次尝试各地址，返回第一条成功的连接或最后一次连接错误。主机名解析和逐个连接都可能阻塞。GUI 应用可以在工作线程解析，再按地址调用 `connect_timeout`。该超时不覆盖解析时间。

## UDP 和事件循环

`UdpSocket::bind(addr)` 后可调用 `send_to(bytes,dst)` 和 `recv_from(buffer)`。后者返回 `Datagram`，其中 `len` 是已复制的长度，`from` 是发送者地址。零长度报文合法。缓冲区不足时剩余部分丢弃。`connect(addr)` 为 UDP 设置默认对端，随后可用 `send`、`recv` 和 `peer_addr`。

套接字默认阻塞。监听器、TCP 流和 UDP 套接字均可调用 `set_nonblocking(true)`，再通过 `as_raw_fd()` 将借用的描述符注册到宿主事件循环。退出前先注销，不能自行关闭描述符。对象析构时关闭，描述符默认带 `CLOEXEC`。

TCP 流和 UDP 套接字支持 `set_read_timeout` 与 `set_write_timeout`，传 `None` 取消，传 `Some` 时必须为正数。Linux 上套接字读写超时和非阻塞暂不可读写都可能返回 EAGAIN，可用 `net::would_block(e)` 判断。需要暂停和恢复的操作应使用单次读写并自行保存偏移，避免在已传输部分数据后重复发送整个缓冲区。

所有网络操作使用 `io::Error`。TCP 流读写保留 `Read(errno)` 和 `Write(errno)`，其他系统调用使用 `Socket(errno)`，信号中断使用 `Interrupted`。解析器错误使用 `Resolve(code)` 保留 EAI 值，连接等待超过指定时限返回 `TimedOut`。

运行 `pixi run std-check` 或 `pixi run target/release/deox test tests/std/net.dx --sanitize=all` 验证 [Deox 回环用例](../tests/std/net.dx)。[Rust 互操作测试](../crates/deox/tests/network.rs) 在 O0 和 O2 下验证空消息、二进制数据及长度边界。测试使用本机 IPv4、IPv6 回环和 localhost，无需外部网络服务。
