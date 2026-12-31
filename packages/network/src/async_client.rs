//! Local Tokio adapter. Each operation owns its input before registration.
//! No Rust future holds a pointer to the caller's Deox coroutine frame.
use super::{bytes, handle, tls_config};
use reqwest::{
    Client, Method, RequestBuilder, Response, Url,
    header::{HeaderName, HeaderValue},
};
use std::{cell::RefCell, error::Error, ptr, rc::Rc, str, time::Duration};
use tokio::time::{Instant, timeout_at};

const INVALID: i64 = -1;
const TIMEOUT: i64 = -2;
const CONNECT: i64 = -3;
const TLS: i64 = -4;
const TRANSPORT: i64 = -5;
const LIMIT: i64 = -6;
const HEADERS: usize = 16384;

fn classify(e: reqwest::Error) -> i64 {
    if e.is_timeout() {
        return TIMEOUT;
    }
    if e.is_builder() {
        return INVALID;
    }
    let mut cause = e.source();
    while let Some(err) = cause {
        if err.is::<rustls::Error>() {
            return TLS;
        }
        // io::Error::source may skip the wrapped error itself. Hyper
        // nests the rustls certificate error inside multiple io::Errors.
        if let Some(inner) = err
            .downcast_ref::<std::io::Error>()
            .and_then(|io| io.get_ref())
        {
            cause = Some(inner);
            continue;
        }
        cause = err.source();
    }
    if e.is_connect() { CONNECT } else { TRANSPORT }
}

fn build(
    root: &[u8],
    max_idle: usize,
    idle: Duration,
    connect: Option<Duration>,
) -> Option<Client> {
    let mut builder = Client::builder()
        .tls_backend_preconfigured(tls_config(root)?)
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .pool_idle_timeout(idle)
        .pool_max_idle_per_host(max_idle);
    if let Some(timeout) = connect {
        builder = builder.connect_timeout(timeout);
    }
    builder.build().ok()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_http_client(p: *const u8, n: usize) -> *mut Client {
    handle(build(
        unsafe { bytes(p, n) },
        8,
        Duration::from_secs(60),
        None,
    ))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_http_client_config(
    p: *const u8,
    n: usize,
    max_idle: usize,
    idle_ns: u64,
    connect_ns: u64,
) -> *mut Client {
    handle(build(
        unsafe { bytes(p, n) },
        max_idle,
        Duration::from_nanos(idle_ns),
        Some(Duration::from_nanos(connect_ns)),
    ))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_http_client_drop(p: *mut Client) {
    drop(unsafe { Box::from_raw(p) })
}

#[derive(Default)]
struct State {
    data: bytes::Bytes,
    response: Option<Response>,
    deadline: Option<Instant>,
    remaining: usize,
    eof: bool,
}
type Exchange = Rc<RefCell<State>>;

#[unsafe(no_mangle)]
extern "C" fn dx_http_exchange() -> *mut Exchange {
    Box::into_raw(Box::new(Exchange::default()))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_http_exchange_drop(p: *mut Exchange) {
    drop(unsafe { Box::from_raw(p) })
}

// Only accessed after join, before the next operation. Deox copies the
// bytes synchronously and never stores the pointer in the public response.
#[unsafe(no_mangle)]
extern "C" fn dx_http_data(exchange: &Exchange, len: &mut usize) -> *const u8 {
    let state = exchange.borrow();
    *len = state.data.len();
    if state.data.is_empty() {
        ptr::null()
    } else {
        state.data.as_ptr()
    }
}

fn request(
    client: &Client,
    method: &[u8],
    url: &[u8],
    headers: &[u8],
    body: &[u8],
) -> Option<RequestBuilder> {
    if headers.len() > HEADERS || url.len() > HEADERS || url.iter().any(|b| *b <= 32 || *b == 127) {
        return None;
    }
    let url = Url::parse(str::from_utf8(url).ok()?).ok()?;
    let method = Method::from_bytes(method).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || method == Method::CONNECT
    {
        return None;
    }
    let mut req = client.request(method, url);
    for row in str::from_utf8(headers).ok()?.split_terminator("\r\n") {
        let (key, value) = row.split_once(':')?;
        let name = HeaderName::from_bytes(key.as_bytes()).ok()?;
        if matches!(
            name.as_str(),
            "host"
                | "connection"
                | "content-length"
                | "transfer-encoding"
                | "upgrade"
                | "trailer"
                | "expect"
                | "te"
                | "proxy-authorization"
        ) {
            return None;
        }
        let value = HeaderValue::from_bytes(value.trim_matches([' ', '\t']).as_bytes()).ok()?;
        req = req.header(name, value);
    }
    if !body.is_empty() {
        req = req.body(body.to_vec());
    }
    Some(req)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_http_send(
    client: &Client,
    exchange: &Exchange,
    m: *const u8,
    mn: usize,
    u: *const u8,
    un: usize,
    h: *const u8,
    hn: usize,
    b: *const u8,
    bn: usize,
    limit: usize,
    nanos: u64,
) -> u64 {
    let request = unsafe {
        request(
            client,
            bytes(m, mn),
            bytes(u, un),
            bytes(h, hn),
            bytes(b, bn),
        )
    };
    let slot = exchange.clone();
    deox_async::register(async move {
        let Some(req) = request else { return INVALID };
        let Some(deadline) = Instant::now().checked_add(Duration::from_nanos(nanos)) else {
            return INVALID;
        };
        let res = match timeout_at(deadline, req.send()).await {
            Ok(Ok(res)) => res,
            Ok(Err(e)) => return classify(e),
            Err(_) => return TIMEOUT,
        };
        if res.content_length().is_some_and(|n| n > limit as u64) {
            return LIMIT;
        }
        let mut data = Vec::new();
        for (name, value) in res.headers() {
            if data.len() + name.as_str().len() + value.len() + 4 > HEADERS {
                return LIMIT;
            }
            data.extend_from_slice(name.as_str().as_bytes());
            data.extend_from_slice(b": ");
            data.extend_from_slice(value.as_bytes());
            data.extend_from_slice(b"\r\n");
        }
        let status = res.status().as_u16();
        *slot.borrow_mut() = State {
            data: data.into(),
            response: Some(res),
            deadline: Some(deadline),
            remaining: limit,
            eof: false,
        };
        i64::from(status)
    })
}

#[unsafe(no_mangle)]
extern "C" fn dx_http_next(exchange: &Exchange) -> u64 {
    let slot = exchange.clone();
    deox_async::register(async move {
        // A cancelled read drops the body immediately, even if the caller
        // keeps the response handle. Never hold a RefCell borrow over await.
        let (mut response, deadline) = {
            let mut s = slot.borrow_mut();
            s.data = bytes::Bytes::new();
            if s.eof {
                return 0;
            }
            let (Some(res), Some(deadline)) = (s.response.take(), s.deadline) else {
                return TRANSPORT;
            };
            (res, deadline)
        };
        loop {
            if Instant::now() >= deadline {
                return TIMEOUT;
            }
            let chunk = match timeout_at(deadline, response.chunk()).await {
                Ok(Ok(Some(data))) => data,
                Ok(Ok(None)) => {
                    slot.borrow_mut().eof = true;
                    return 0;
                }
                Ok(Err(e)) => return classify(e),
                Err(_) => return TIMEOUT,
            };
            if chunk.is_empty() {
                continue;
            }
            let mut s = slot.borrow_mut();
            if chunk.len() > s.remaining {
                return LIMIT;
            }
            let len = chunk.len();
            s.remaining -= len;
            s.data = chunk;
            s.response = Some(response);
            return len as i64;
        }
    })
}
