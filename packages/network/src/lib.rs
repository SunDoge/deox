//! Protocol adapters for Deox. The caller owns the socket during
//! construction. Handles are uniquely owned and buffers are borrowed for one call.
#[cfg(feature = "async-client")]
mod async_client;

use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName},
};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    ptr, slice, str,
};
use tungstenite::{Message, WebSocket, client::IntoClientRequest, protocol::WebSocketConfig};

fn duplicate(fd: isize) -> Option<TcpStream> {
    #[cfg(unix)]
    let socket = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.try_into().ok()?) };
    #[cfg(windows)]
    let socket = unsafe { std::os::windows::io::BorrowedSocket::borrow_raw(fd as _) };
    Some(socket.try_clone_to_owned().ok()?.into())
}

unsafe fn bytes<'a>(p: *const u8, n: usize) -> &'a [u8] {
    if n == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(p, n) }
    }
}

enum Wire {
    Plain(TcpStream),
    Client(Box<StreamOwned<ClientConnection, TcpStream>>),
    Server(Box<StreamOwned<ServerConnection, TcpStream>>),
}
impl Read for Wire {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(b),
            Self::Client(s) => s.read(b),
            Self::Server(s) => s.read(b),
        }
    }
}
impl Write for Wire {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(s) => s.write(b),
            Self::Client(s) => s.write(b),
            Self::Server(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(s) => s.flush(),
            Self::Client(s) => s.flush(),
            Self::Server(s) => s.flush(),
        }
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        match self {
            Self::Plain(_) => return,
            Self::Client(s) => s.conn.send_close_notify(),
            Self::Server(s) => s.conn.send_close_notify(),
        }
        let _ = self.flush();
    }
}

fn tls_config(root: &[u8]) -> Option<ClientConfig> {
    let mut roots = RootCertStore::empty();
    if root.is_empty() {
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    } else {
        roots.add(CertificateDer::from(root.to_vec())).ok()?;
    }
    let cfg =
        ClientConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .ok()?
            .with_root_certificates(roots)
            .with_no_client_auth();
    Some(cfg)
}

fn client(mut tcp: TcpStream, host: &str, root: &[u8]) -> Option<Wire> {
    let cfg = tls_config(root)?;
    let mut conn =
        ClientConnection::new(cfg.into(), ServerName::try_from(host.to_owned()).ok()?).ok()?;
    conn.complete_io(&mut tcp).ok()?;
    Some(Wire::Client(Box::new(StreamOwned::new(conn, tcp))))
}
fn server(mut tcp: TcpStream, cert: &[u8], key: &[u8]) -> Option<Wire> {
    let cfg =
        ServerConfig::builder_with_provider(rustls::crypto::aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .ok()?
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert.to_vec())],
                PrivatePkcs8KeyDer::from(key.to_vec()).into(),
            )
            .ok()?;
    let mut conn = ServerConnection::new(cfg.into()).ok()?;
    conn.complete_io(&mut tcp).ok()?;
    Some(Wire::Server(Box::new(StreamOwned::new(conn, tcp))))
}

fn handle<T>(v: Option<T>) -> *mut T {
    v.map_or(ptr::null_mut(), |x| Box::into_raw(Box::new(x)))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_tls_new(
    fd: isize,
    accept: bool,
    h: *const u8,
    hn: usize,
    c: *const u8,
    cn: usize,
    k: *const u8,
    kn: usize,
) -> *mut Wire {
    handle(duplicate(fd).and_then(|tcp| unsafe {
        if accept {
            server(tcp, bytes(c, cn), bytes(k, kn))
        } else {
            client(tcp, str::from_utf8(bytes(h, hn)).ok()?, bytes(c, cn))
        }
    }))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_tls_drop(p: *mut Wire) {
    drop(unsafe { Box::from_raw(p) })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_tls_read(p: &mut Wire, b: *mut u8, n: usize) -> isize {
    if n == 0 {
        return 0;
    }
    p.read(unsafe { slice::from_raw_parts_mut(b, n) })
        .map_or(-1, |n| n as isize)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_tls_write(p: &mut Wire, b: *const u8, n: usize) -> isize {
    p.write(unsafe { bytes(b, n) }).map_or(-1, |n| n as isize)
}
#[unsafe(no_mangle)]
extern "C" fn dx_tls_flush(p: &mut Wire) -> bool {
    p.flush().is_ok()
}

const LIMIT: usize = 1024 * 1024;
type Ws = WebSocket<Wire>;
fn config() -> Option<WebSocketConfig> {
    Some(
        WebSocketConfig::default()
            .max_frame_size(Some(LIMIT))
            .max_message_size(Some(LIMIT)),
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_ws_server(
    fd: isize,
    c: *const u8,
    cn: usize,
    k: *const u8,
    kn: usize,
) -> *mut Ws {
    handle(duplicate(fd).and_then(|tcp| unsafe {
        let wire = server(tcp, bytes(c, cn), bytes(k, kn))?;
        tungstenite::accept_with_config(wire, config()).ok()
    }))
}

fn upgrade(tcp: TcpStream, url: &str, accept: bool, root: &[u8]) -> Option<Ws> {
    if accept {
        return tungstenite::accept_with_config(Wire::Plain(tcp), config()).ok();
    }
    let req = url.into_client_request().ok()?;
    let wire = match req.uri().scheme_str()? {
        "ws" if root.is_empty() => Wire::Plain(tcp),
        "wss" => client(tcp, req.uri().host()?.trim_matches(['[', ']']), root)?,
        _ => return None,
    };
    Some(
        tungstenite::client::client_with_config(req, wire, config())
            .ok()?
            .0,
    )
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_ws_new(
    fd: isize,
    accept: bool,
    url: *const u8,
    n: usize,
    root: *const u8,
    rn: usize,
) -> *mut Ws {
    handle(duplicate(fd).and_then(|tcp| unsafe {
        upgrade(
            tcp,
            str::from_utf8(bytes(url, n)).ok()?,
            accept,
            bytes(root, rn),
        )
    }))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_ws_drop(p: *mut Ws) {
    drop(unsafe { Box::from_raw(p) })
}
#[unsafe(no_mangle)]
extern "C" fn dx_ws_close(p: &mut Ws) -> bool {
    p.close(None).is_ok()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_ws_send(p: &mut Ws, text: bool, b: *const u8, n: usize) -> bool {
    if n > LIMIT {
        return false;
    }
    let data = unsafe { bytes(b, n) };
    let msg = if text {
        let Ok(s) = str::from_utf8(data) else {
            return false;
        };
        Message::text(s.to_owned())
    } else {
        Message::binary(data.to_vec())
    };
    p.send(msg).is_ok()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_ws_read(p: &mut Ws, b: *mut u8, n: usize, text: &mut bool) -> isize {
    loop {
        let Ok(msg) = p.read() else {
            return -1;
        };
        match msg {
            Message::Close(_) => {
                let _ = p.flush();
                return -2;
            }
            Message::Ping(_) => {
                if p.flush().is_err() {
                    return -1;
                }
                continue;
            }
            Message::Pong(_) => continue,
            Message::Text(_) | Message::Binary(_) => {
                *text = msg.is_text();
                let data = msg.into_data();
                if data.len() > n {
                    return -3;
                }
                if !data.is_empty() {
                    unsafe {
                        ptr::copy_nonoverlapping(data.as_ptr(), b, data.len());
                    }
                }
                return data.len() as isize;
            }
            _ => return -1,
        }
    }
}
