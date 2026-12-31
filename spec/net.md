# std::net

[套接字层](../lib/net.dx) 与 [HTTP/1.1](../lib/http.dx) 用 Deox 实现，可单独使用。Linux 直接调用 libc。macOS 和 Windows 的 Zig 交叉构建按需编入 [C 适配层](../lib/net_port.c)，处理 Darwin 可变参数、Winsock 初始化和系统调用参数宽度。Windows 可执行文件自动链接 ws2_32。静态库由最终宿主链接 ws2_32，直接导出目标文件时宿主还要编译适配层。Wasm 暂无套接字后端。

Linux x86_64 已运行回环测试。运行 `pixi run cross-check` 可验证 macOS 和 Windows 上 x86_64、AArch64 的原生套接字示例编译和链接。这些目标尚未在对应系统运行，交叉检查不包括 TLS 和 WebSocket 依赖。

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

套接字默认阻塞。监听器、TCP 流和 UDP 套接字均可调用 `set_nonblocking(true)`，再通过 `as_raw_fd()` 将借用的描述符注册到宿主事件循环。退出前先注销，不能自行关闭描述符。对象析构时关闭，Unix 描述符默认带 `CLOEXEC`，Windows 使用不可继承的 Winsock 句柄。

TCP 流和 UDP 套接字支持 `set_read_timeout` 与 `set_write_timeout`，传 `None` 取消，传 `Some` 时必须为正数。Windows 超时向上取整到毫秒。Linux 上套接字读写超时和非阻塞暂不可读写都可能返回 EAGAIN，可用 `net::would_block(e)` 判断。需要暂停和恢复的操作应使用单次读写并自行保存偏移，避免在已传输部分数据后重复发送整个缓冲区。

所有网络操作使用 `io::Error`。TCP 流读写保留 `Read(errno)` 和 `Write(errno)`，其他系统调用使用 `Socket(errno)`，信号中断使用 `Interrupted`。解析器错误使用 `Resolve(code)` 保留 EAI 值，连接等待超过指定时限返回 `TimedOut`。

运行 `pixi run std-check` 或 `pixi run target/release/deox test tests/std/net.dx --sanitize=all` 验证 [Deox 回环用例](../tests/std/net.dx)。[Rust 互操作测试](../crates/deox/tests/network.rs) 在 O0 和 O2 下验证空消息、二进制数据及长度边界。测试使用本机 IPv4、IPv6 回环和 localhost，无需外部网络服务。

## HTTP/1.1

`http::get(host,port,target,limit)` 发送明文 GET，返回带状态码、原始头部和字节正文的 `Response`。非 2xx 状态也返回响应。请求目标使用以斜杠开头的路径，可带查询参数。需要控制超时、发送 POST 或使用 TLS 时，可直接组合流接口。

```deox
import std::core;
import std::http;
import std::io;
import std::net;
import std::tls;

fn fetch(host:&[u8])->core::Result<http::Response,io::Error> {
    let tcp=net::TcpStream::connect_host(host,443)?;
    let mut stream=tls::client(tcp,host)?;
    http::write_request(&mut stream,"GET",host,"/","")?;
    let mut reader=io::buffered(&mut stream);
    http::read_response(&mut reader,1048576)
}
```

服务端对接收的流调用 `http::read_request(&mut stream,limit)`，用 `http::header(req.headers.as_slice(),"Content-Type")` 借用首个匹配值。调用 `http::write_response(&mut stream,200,"text/plain","ok")` 后关闭连接。[回环示例](../tests/std/http.dx) 覆盖二进制 POST、分块与错误处理。直接解析不会预读下一条消息。用 `io::buffered` 可减少小读取次数，需保留同一读取器直到读完，丢弃它会丢弃尚未消费的数据。

当前按单次请求和响应设计。写入时使用 `Connection: close`。支持 Content-Length、基本 chunked 和读到 EOF 的响应。元数据总预算 16 KiB，包含起始行、头部和分块开销。正文另受调用方上限约束。拒绝重复长度、长度与分块并存、缺少 Host 的请求。尚不支持 HEAD、CONNECT、Expect、1xx、分块扩展、尾部字段、自动重定向或解压。同步调用没有默认截止时间，面对慢连接应先设置套接字读写超时。

## TLS 与 WebSocket

[可选网络库](../packages/network) 是独立 Cargo 项目，使用 rustls、webpki-roots 和 tungstenite。首次构建后可复用静态库。Linux 下用同一个 Pixi Clang 工具链构建并链接，避免系统 libc 版本差异。

```sh
pixi run network-check
pixi run target/debug/deox build tests/network.dx \
  --link "$PWD/target/net-sdk/release/libdeox_network.a" -o target/protocol
```

`network-check` 使用 OpenSSL 命令行生成临时证书和私钥，运行 [Python 互操作测试](../scripts/network-check.py) 和 [Deox 测试程序](../tests/network.dx)。测试只连接回环地址，测试程序的标准输入由脚本提供。单独预编译可执行 `pixi run env CC=clang cargo build --release --locked --manifest-path packages/network/Cargo.toml --target-dir target/net-sdk`。

- `tls::client(socket,host)` 消费阻塞 TCP 流，按主机名和内置根证书校验。传入未带端口的主机名。`client_with_root` 仅信任指定 DER 根证书。`tls::server(socket,cert,key)` 接收一张 DER 服务端证书和未加密 PKCS#8 DER 私钥。握手与传输错误归为 `io::Error::Tls`。流实现 `io::Read` 与 `io::Write`。
- `websocket::client(socket,url)` 接受完整的 ws 或 wss URL，调用者负责连接对应地址。`client_with_root` 用于私有 CA 的 wss。`accept` 和 `accept_tls` 用于服务端。两端均支持 `send_text`、`send_binary` 和 `receive`。单帧、整条消息各限 1 MiB。接收返回 `Some(Message)`，用 `len` 和 `text` 访问缓冲区及判断类型。缓冲区不足时消息已消费，返回 `TooLarge`。收到关闭帧返回 `None`。主动 `close()` 后继续接收至关闭或超时，再释放连接。

## Tokio 就绪通知

[Deox 端](../lib/async_net.dx) 和 [Rust 宿主](../examples/tokio/network.rs) 复用 `std::task` 注册机制。将 TCP 流设为非阻塞，在 WouldBlock 时调用 `async_net::readable(&stream)` 或 `writable`，再用 `task::join(request).await` 等待。返回 0 后重试 I/O，仍需处理再次 WouldBlock。宿主复制句柄并在任务完成或取消时释放。每次等待会产生一次复制和注册。

运行 `pixi run tokio-check` 验证 Debug 和 Release 下的读写唤醒及取消。示例只在本机同步建立连接。直接调用 `std::net` 的主机名解析、连接和 `std::tls`、`std::http`、`std::websocket` 的同步接口仍会阻塞。GUI 访问 HTTP 或 HTTPS 时可用下方的异步客户端。

## 异步 HTTP 和 HTTPS 客户端

[`std::async_http`](../lib/async_http.dx) 通过 [Tokio 宿主适配器](../packages/network/src/async_client.rs) 驱动 HTTP/1.1。创建一个 `Client` 并在多次请求之间复用，让连接池和 TLS 配置保持有效。每个目标最多保留 8 条空闲连接，空闲超时 60 秒。

```deox
import std::async_http;
import std::core;
import std::http;
import std::time;

async fn download(client:&async_http::Client,url:&[u8])->core::Result<http::Response,async_http::Error> {
    let timeout=time::Duration::from_secs(5);
    client.get(url,1048576,timeout).await
}
```

- `Client::new()` 使用 webpki-roots。`Client::with_root(der)` 只信任指定的 DER 根证书。两种模式都校验服务端名称。同步和异步 TLS 共享显式指定的 rustls AWS-LC 配置。
- `get(url,limit,timeout)`、`post(url,body,limit,timeout)` 和 `request(method,url,headers,body,limit,timeout)` 等待完整响应。非 2xx 状态仍返回 `http::Response`，可用 `http::header(res.headers.as_slice(),"Content-Type")` 查字段。请求体在提交时复制到宿主，支持二进制。当前不提供流式上传。
- `send(method,url,headers,body,limit,timeout)` 收到响应头后返回。对可变响应调用 `response.read_chunk(&mut dst).await?`，把一个数据块追加到调用方的 `Vec<u8>`，返回追加字节数。零表示结束。每次处理完可用 `dst.clear()` 复用容量。数据块与 HTTP 分块边界没有一一对应关系。读取失败或取消后应丢弃响应。
- URL 使用完整的 http 或 https 地址，禁止携带账号、密码或片段。自定义头按 CRLF 分隔，例如 `"Content-Type: application/json\r\nX-Mode: preview"`。传空串可省略。连接、Host、正文长度和传输编码等字段由宿主管理。不自动跟随重定向，不读取系统代理，不自动解压。
- 请求头输入和整理后的响应头各限 16 KiB。正文限制按字节累计，适用于固定长度和流式读取。超限返回 `TooLarge`。超时必须大于零，覆盖 DNS、TCP、TLS、发送、等待响应及后续读正文的总时间。流式消费中自行暂停的时间也计入预算。
- 取消根任务会释放 `std::task` 注册和未完成的响应。已提交的请求可能已在服务端执行，底层系统解析调用也可能稍后才结束。Rust Future 不持有指向 Deox 帧的借用。

### 宿主集成

参考 [Cargo 配置](../examples/async-http/Cargo.toml)、[构建脚本](../examples/async-http/build.rs) 和 [Rust 入口](../examples/async-http/host.rs)。在同一个 Rust 可执行文件中依赖 `deox-async` 和启用 `async-client` 的 `deox-network`，写 `use deox_network as _;` 保留适配器。Tokio 运行时启用 I/O 与时间驱动，在同一线程上轮询和销毁 Deox 任务。两个库需要共享同一份 `deox-async` 任务注册表。同步网络库默认不启用此特性。

运行 `pixi run network-check`，用本机 Python 服务端验证 [Deox 示例](../examples/async-http/app.dx) 的 Debug 和 Release 构建，包括连接复用、并发、证书校验、握手超时、响应截断、大小限制及中途取消。当前仅在 Linux x86_64 验证了异步客户端。

### 客户端连接池参数

`async_http::Client::configured(root, options)` 接受可选根证书字节和 `async_http::Options(max_idle_per_host, idle_timeout, connect_timeout)`。空字节串使用内置根证书。空闲上限为 0 时关闭连接复用。两个时长都必须大于零，连接超时包含 TLS 握手，请求自己的总时限仍覆盖响应体读取。原有 `Client::new()` 保持每个主机最多 8 条空闲连接和 60 秒空闲超时。

本地网络测试用同一条连接验证三次连续请求，再用禁用连接池的客户端验证两次独立连接。另一个测试让服务器接受 TCP 后停在 TLS 握手，确认连接超时早于总超时。
