//! Native boundary. Deox owns the request policy, async client, action reducer
//! and view declaration. Plico owns the window, focus, input and clipboard.
use deox_network as _;
use plico_tree::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    env, fs,
    io::{self, Write},
    path::PathBuf,
    sync::mpsc,
    time::Instant,
};
use tokio::sync::oneshot;
mod widgets;
use widgets::Op;
#[allow(dead_code)]
mod dx {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
type Handle = *mut dx::Desktop;

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Form {
    url: String,
    headers: String,
    body: String,
    name: String,
    method: u32,
    timeout: u32,
}
#[derive(Default)]
struct Reply {
    status: u32,
    headers: String,
    body: String,
    pretty: String,
    bytes: usize,
    elapsed: u64,
}
impl Reply {
    fn text(&self, pane: u32) -> &str {
        match pane {
            1 => &self.body,
            2 => &self.headers,
            _ => &self.pretty,
        }
    }
}

struct Desktop {
    form: Form,
    ops: Vec<Op>,
    saved: Vec<Form>,
    file: PathBuf,
    notice: String,
    reply: Option<Reply>,
    clipboard: Option<arboard::Clipboard>,
    revision: u64,
}
impl Desktop {
    fn new(file: PathBuf) -> io::Result<Self> {
        let (saved, notice) = match read_forms(&file) {
            Ok(list) => (list, String::new()),
            Err(_) => (
                vec![],
                "Unable to read saved requests. File left untouched.".into(),
            ),
        };
        Ok(Self {
            file,
            saved,
            form: Form::default(),
            ops: vec![],
            notice,
            reply: None,
            clipboard: None,
            revision: 0,
        })
    }
    fn handle(&mut self) -> Handle {
        std::ptr::from_mut(self).cast()
    }
    fn save(&mut self, index: usize, method: u32, timeout: u32, remove: bool) -> io::Result<()> {
        if self.saved != read_forms(&self.file)? {
            return Err(io::Error::other(
                "Saved requests changed on disk. Reopen Relay.",
            ));
        }
        let mut next = self.saved.clone();
        if remove {
            next.remove(index);
        } else {
            let mut f = self.form.clone();
            f.method = method;
            f.timeout = timeout;
            if index == next.len() {
                next.push(f);
            } else {
                next[index] = f;
            }
        }
        let bytes = serde_json::to_vec_pretty(&next)?;
        if bytes.len() > 4 * 1024 * 1024 || next.len() > 200 {
            return Err(io::Error::other("Library full (200 requests / 4 MiB)"));
        }
        if let Some(dir) = self.file.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = self
            .file
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let mut out = opts.open(&temp)?;
        let result = out
            .write_all(&bytes)
            .and_then(|_| out.sync_all())
            .and_then(|_| fs::rename(&temp, &self.file));
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result?;
        self.saved = next;
        Ok(())
    }
}
fn read_forms(path: &PathBuf) -> io::Result<Vec<Form>> {
    if fs::metadata(path).is_ok_and(|m| m.len() > 4 * 1024 * 1024) {
        return Err(io::Error::other("Request library exceeds 4 MiB"));
    }
    let data = match fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        result => result?,
    };
    let list: Vec<Form> = serde_json::from_slice(&data)?;
    if list.len() > 200
        || list
            .iter()
            .any(|f| f.method > 5 || !matches!(f.timeout, 5 | 15 | 30 | 60))
    {
        return Err(io::Error::other("Invalid saved request data"));
    }
    Ok(list)
}

// All UI callbacks run synchronously on the declaring thread. A handle
// points to the Desktop passed to the current relay_action or relay_view.
unsafe fn desktop<'a>(p: Handle) -> &'a mut Desktop {
    unsafe { &mut *p.cast::<Desktop>() }
}
unsafe fn string(p: *const u8, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned()
}
fn view(s: &str, n: *mut usize) -> *const u8 {
    unsafe { *n = s.len() };
    s.as_ptr()
}

const _: dx::draft = draft;
#[unsafe(no_mangle)]
unsafe extern "C" fn draft(
    p: Handle,
    name: *const u8,
    a: usize,
    url: *const u8,
    b: usize,
    headers: *const u8,
    c: usize,
    body: *const u8,
    d: usize,
) {
    unsafe {
        desktop(p).form = Form {
            name: string(name, a),
            url: string(url, b),
            headers: string(headers, c),
            body: string(body, d),
            ..Default::default()
        };
    }
}
const _: dx::field = field;
#[unsafe(no_mangle)]
unsafe extern "C" fn field(p: Handle, id: u32, n: *mut usize) -> *const u8 {
    let d = unsafe { &*p.cast::<Desktop>() };
    view(
        match id {
            0 => &d.form.url,
            3 => &d.form.name,
            4 => &d.notice,
            _ => &d.saved[(id - 100) as usize].name,
        },
        n,
    )
}
const _: dx::load_saved = load_saved;
#[unsafe(no_mangle)]
unsafe extern "C" fn load_saved(p: Handle, index: u32, seconds: *mut u32) -> u32 {
    let d = unsafe { desktop(p) };
    d.form = d.saved[index as usize].clone();
    unsafe {
        *seconds = d.form.timeout;
    }
    d.form.method
}
const _: dx::persist_request = persist_request;
#[unsafe(no_mangle)]
unsafe extern "C" fn persist_request(
    p: Handle,
    index: u32,
    method: u32,
    seconds: u32,
    remove: bool,
) -> bool {
    let d = unsafe { desktop(p) };
    match d.save(index as usize, method, seconds, remove) {
        Ok(()) => true,
        Err(e) => {
            d.notice = format!("Save failed · {e}");
            false
        }
    }
}
const _: dx::note = note;
#[unsafe(no_mangle)]
unsafe extern "C" fn note(p: Handle, msg: *const u8, n: usize) {
    unsafe {
        desktop(p).notice = string(msg, n);
    }
}
const _: dx::copy_response = copy_response;
#[unsafe(no_mangle)]
unsafe extern "C" fn copy_response(p: Handle, pane: u32) -> bool {
    let d = unsafe { desktop(p) };
    if d.clipboard.is_none() {
        d.clipboard = arboard::Clipboard::new().ok();
    }
    let (Some(clipboard), Some(reply)) = (&mut d.clipboard, &d.reply) else {
        return false;
    };
    clipboard.set_text(reply.text(pane)).is_ok()
}

// The worker processes one request at a time. Borrowed strings outlive the
// local Deox future, including cancellation, and never point into editable UI.
thread_local! {
    static INPUT:RefCell<Option<Form>>=const{RefCell::new(None)};
    static OUTPUT:RefCell<Option<Reply>>=const{RefCell::new(None)};
}
const _: dx::part = part;
#[unsafe(no_mangle)]
unsafe extern "C" fn part(id: u32, n: *mut usize) -> *const u8 {
    INPUT.with_borrow(|input| {
        let f = input.as_ref().unwrap();
        view(
            match id {
                0 => &f.url,
                1 => &f.headers,
                _ => &f.body,
            },
            n,
        )
    })
}
const _: dx::deliver = deliver;
#[unsafe(no_mangle)]
unsafe extern "C" fn deliver(status: u32, h: *const u8, hn: usize, b: *const u8, bn: usize) {
    let body = unsafe { string(b, bn) };
    let pretty = (body.len() <= 65536)
        .then(|| serde_json::from_str::<serde_json::Value>(&body).ok())
        .flatten()
        .and_then(|v| serde_json::to_string_pretty(&v).ok())
        .unwrap_or_else(|| body.clone());
    OUTPUT.replace(Some(Reply {
        status,
        headers: unsafe { string(h, hn) },
        body,
        pretty,
        bytes: bn,
        elapsed: 0,
    }));
}

async fn execute(
    mut form: Form,
    method: u32,
    timeout: u32,
    mut cancel: oneshot::Receiver<()>,
) -> Option<Reply> {
    form.headers = form
        .headers
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\r\n");
    INPUT.replace(Some(form));
    OUTPUT.take();
    let start = Instant::now();
    let result = tokio::select! {
            biased;
            _ = &mut cancel => None,
            _ = unsafe{dx::relay_send(method,timeout)} => {
                OUTPUT.take().map(|mut reply| {reply.elapsed=start.elapsed().as_millis() as u64;reply})
            }
    };
    INPUT.take();
    result
}

struct Work {
    form: Form,
    method: u32,
    timeout: u32,
    stop: oneshot::Receiver<()>,
    tx: mpsc::Sender<Reply>,
    wake: Option<plico_desktop::WakeCallback>,
}

fn worker() -> io::Result<tokio::sync::mpsc::UnboundedSender<Work>> {
    let (send, mut recv) = tokio::sync::mpsc::unbounded_channel::<Work>();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("relay-http".into())
        .spawn(move || {
            runtime.block_on(async move {
                while let Some(job) = recv.recv().await {
                    if let Some(reply) = execute(job.form, job.method, job.timeout, job.stop).await
                    {
                        let _ = job.tx.send(reply);
                    }
                    drop(job.tx);
                    if let Some(wake) = job.wake {
                        wake();
                    }
                }
            })
        })?;
    Ok(send)
}

struct App {
    worker: tokio::sync::mpsc::UnboundedSender<Work>,
    desktop: Desktop,
    state: dx::State,
    pending: Option<u32>,
    wake: Option<plico_desktop::WakeCallback>,
    job: Option<(oneshot::Sender<()>, mpsc::Receiver<Reply>)>,
}
impl App {
    fn new(file: PathBuf) -> io::Result<Self> {
        let mut desktop = Desktop::new(file)?;
        let notice = std::mem::take(&mut desktop.notice);
        let state = dx::State {
            method: 0,
            tab: 0,
            pane: 0,
            active: 0,
            timeout: 15,
            dialog: 0,
            busy: 0,
            status: 0,
            saved: desktop.saved.len() as u32,
            elapsed: 0,
            bytes: 0,
        };
        let mut app = Self {
            worker: worker()?,
            desktop,
            state,
            pending: None,
            wake: None,
            job: None,
        };
        app.action(1);
        app.action(5); // The initial demo executes locally, without a network request.
        let (_cancel, rx) = app
            .job
            .take()
            .ok_or_else(|| io::Error::other("Could not start the local example"))?;
        app.receive(
            rx.recv_timeout(std::time::Duration::from_secs(5))
                .map_err(io::Error::other)?,
        );
        app.desktop.notice = notice;
        Ok(app)
    }
    fn receive(&mut self, r: Reply) {
        self.state.elapsed = r.elapsed;
        self.state.status = r.status;
        self.state.bytes = r.bytes;
        self.desktop.reply = Some(r);
        self.state.busy = 0;
    }
    fn action(&mut self, a: u32) {
        let effect = unsafe { dx::relay_action(self.desktop.handle(), &mut self.state, a) };
        match effect {
            1 => {
                self.desktop.reply = None;
                self.state.status = 0;
                let form = self.desktop.form.clone();
                let (method, timeout) = (self.state.method, self.state.timeout);
                let (tx, rx) = mpsc::channel();
                let (cancel, stop) = oneshot::channel();
                let wake = self.wake.clone();
                self.job = Some((cancel, rx));
                if self
                    .worker
                    .send(Work {
                        form,
                        method,
                        timeout,
                        stop,
                        tx,
                        wake,
                    })
                    .is_err()
                {
                    self.job = None;
                    self.state.busy = 0;
                    self.desktop.notice = "Request worker stopped".into();
                }
            }
            2 => {
                if let Some((cancel, _)) = self.job.take() {
                    let _ = cancel.send(());
                }
            }
            3 => {
                self.desktop.reply = None;
                self.desktop.revision += 1;
            }
            _ => {}
        }
    }
}

impl TreeView for App {
    fn show(&mut self, ui: &mut Ui<'_>) {
        let d = &mut self.desktop;
        d.ops.clear();
        unsafe {
            dx::relay_view(d.handle(), &self.state);
        }
        let ops = std::mem::take(&mut d.ops);
        widgets::render(ui, &mut ops.iter(), self);
        self.desktop.ops = ops;
    }
    fn commit_declaration(&mut self) -> bool {
        if let Some(a) = self.pending.take() {
            self.action(a);
            true
        } else {
            false
        }
    }
    fn discard_declaration(&mut self) {
        self.pending = None;
    }
    fn set_wake_callback(&mut self, wake: plico_desktop::WakeCallback) {
        self.wake = Some(wake);
    }
    fn poll_updates(&mut self) -> bool {
        let Some((_, rx)) = &self.job else {
            return false;
        };
        match rx.try_recv() {
            Ok(r) => self.receive(r),
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(_) => self.desktop.notice = "Request worker stopped".into(),
        }
        self.job = None;
        self.state.busy = 0;
        true
    }
}

pub(crate) fn main() -> Result<(), Box<dyn std::error::Error>> {
    let file = env::var_os("RELAY_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let base = env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".local/share")
                });
            base.join("deox-relay/requests.json")
        });
    let app = App::new(file)?;
    if let Some(path) = env::var_os("RELAY_CAPTURE") {
        let scenario = plico_desktop::PreviewScenario::<()> {
            viewport: plico_desktop::PreviewViewport {
                width: 1080,
                height: 780,
                scale: 1.,
            },
            ..Default::default()
        };
        scenario.render_tree(|_| app)?.write_png(path)?;
    } else {
        plico_desktop::run_tree_with_services(
            app,
            plico_desktop::WindowOptions::titled("Relay", 1080, 780).min_inner_size(940, 700),
            plico_desktop::DesktopServices::interactive(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
