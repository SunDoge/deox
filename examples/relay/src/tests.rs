use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    net::{TcpListener, TcpStream},
    time::Duration,
};

fn wait(app: &mut App) {
    let start = Instant::now();
    while !app.poll_updates() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.state.busy, 0);
}

#[test]
fn offline_examples_and_saved_requests() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("requests.json");
    let mut app = App::new(path.clone()).unwrap();
    assert_eq!(app.state.status, 200);
    assert!(app.desktop.reply.as_ref().unwrap().pretty.contains("\n"));
    app.action(3);
    app.action(5);
    wait(&mut app);
    assert_eq!(app.state.status, 404);
    app.action(2);
    app.desktop.form.body = r#"{"message":"你好"}"#.into();
    app.action(5);
    wait(&mut app);
    assert_eq!(app.state.status, 201);
    assert_eq!(
        app.desktop.reply.as_ref().unwrap().body,
        app.desktop.form.body
    );
    assert!(!path.exists());
    app.action(42);
    app.action(7);
    app.action(51);
    assert_eq!(app.state.saved, 1);
    let mut reopened = App::new(path.clone()).unwrap();
    reopened.action(100);
    assert_eq!(reopened.state.timeout, 30);
    assert_eq!(reopened.state.method, 1);
    assert_eq!(reopened.desktop.form.body, app.desktop.form.body);
    reopened.action(9);
    reopened.action(8);
    assert_eq!(read_forms(&path).unwrap().len(), 1);
    reopened.action(9);
    reopened.action(52);
    assert!(read_forms(&path).unwrap().is_empty());
    app.action(7);
    app.action(51);
    assert!(app.desktop.notice.contains("changed on disk"));
}

#[test]
fn invalid_data_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("requests.json");
    fs::write(&path, b"broken").unwrap();
    let mut app = App::new(path.clone()).unwrap();
    assert!(!app.desktop.notice.is_empty());
    app.action(7);
    app.action(51);
    assert_eq!(fs::read(path).unwrap(), b"broken");
    app.action(4);
    app.action(5);
    assert!(app.job.is_none());
    assert!(app.desktop.notice.contains("URL"));
}

fn accept(listener: &TcpListener) -> TcpStream {
    let start = Instant::now();
    listener.set_nonblocking(true).unwrap();
    loop {
        if let Ok((s, _)) = listener.accept() {
            s.set_nonblocking(false).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            return s;
        }
        assert!(start.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn sends_real_http_and_cancels_inflight_body() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(dir.path().join("store")).unwrap();
    let (signal, notified) = mpsc::channel();
    app.set_wake_callback(std::sync::Arc::new(move || {
        let _ = signal.send(());
    }));
    app.action(4);
    app.action(31);
    app.desktop.form.url = format!("http://{}/message", listener.local_addr().unwrap());
    app.desktop.form.headers = "Content-Type: application/json\nX-Check: yes".into();
    app.desktop.form.body = "{}".into();
    app.action(5);
    let mut socket = accept(&listener);
    let mut read = BufReader::new(&socket);
    let mut line = String::new();
    read.read_line(&mut line).unwrap();
    assert_eq!(line, "POST /message HTTP/1.1\r\n");
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(read.read_line(&mut headers).unwrap() > 0);
    }
    assert!(headers.to_lowercase().contains("x-check: yes"));
    let mut body = [0; 2];
    read.read_exact(&mut body).unwrap();
    assert_eq!(&body, b"{}");
    socket
        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 2\r\nX-Id: 42\r\n\r\nok")
        .unwrap();
    notified.recv_timeout(Duration::from_secs(3)).unwrap();
    wait(&mut app);
    assert_eq!(app.state.status, 202);
    assert!(
        app.desktop
            .reply
            .as_ref()
            .unwrap()
            .headers
            .contains("x-id: 42")
    );
    app.action(5);
    let mut slow = accept(&listener);
    let mut request = BufReader::new(&slow);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert!(request.read_line(&mut head).unwrap() > 0);
    }
    request.read_exact(&mut body).unwrap();
    slow.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\nx")
        .unwrap();
    app.action(5);
    assert_eq!(app.state.busy, 0);
    match slow.read(&mut body) {
        Ok(0) => (),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => (),
        result => panic!("expected a closed connection, got {result:?}"),
    }
    app.action(1);
    app.action(5);
    wait(&mut app);
    assert_eq!(app.state.status, 200);
}
