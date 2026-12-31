//! Host implementation of std::async_net. The caller supplies a live,
//! nonblocking socket. Cancellation drops the registration and duplicate.
use std::net::TcpStream;

unsafe fn duplicate(fd: isize) -> std::io::Result<TcpStream> {
    #[cfg(unix)]
    let socket = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd as _) };
    #[cfg(windows)]
    let socket = unsafe { std::os::windows::io::BorrowedSocket::borrow_raw(fd as _) };
    Ok(socket.try_clone_to_owned()?.into())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_net_ready(fd: isize, write: bool) -> u64 {
    let socket = unsafe { duplicate(fd) };
    deox_async::register(async move {
        let Ok(stream) = socket.and_then(tokio::net::TcpStream::from_std) else {
            return -1;
        };
        let ready = if write {
            stream.writable().await
        } else {
            stream.readable().await
        };
        if ready.is_ok() { 0 } else { -1 }
    })
}
