use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    process::{Command, Stdio},
};

fn driver() -> Command {
    Command::new(env!("CARGO_BIN_EXE_deox"))
}

#[test]
fn semantic_queries_respect_shadowing_and_methods() {
    let src = "struct Foo { value: i32 }
impl Foo { fn number(&self)->i32 { self.value } }
fn main()->i32 {
    let foo=Foo(42);
    if true { let foo=1; assert(foo == 1); }
    foo.number()
}
fn read(x: &Foo)->i32{x.number()}";
    let query = |pos: &str| {
        let mut child = driver()
            .args(["query", "main.dx", "--stdin", "--json", "--at", pos])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(src.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(query("5:33")[0]["detail"], "foo: i32");
    assert_eq!(query("6:5")[0]["detail"], "foo: Foo");
    assert_eq!(query("6:10")[0]["name"], "number");
    assert_eq!(query("4:14")[0]["kind"], "struct");
    assert_eq!(query("8:13")[0]["name"], "Foo");
    assert_eq!(query("2:42")[0]["detail"], "value: i32");
}

#[test]
fn editor_and_cli_share_navigation_and_full_buffer_updates() {
    let root = std::env::temp_dir().join(format!("deox 读 nav {}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let file = root.join("main.dx");
    fs::write(
        root.join("math.dx"),
        "pub fn twice(x:i32)->i32{x+x}\nfn hidden()->i32{0}",
    )
    .unwrap();
    let src = "import app::math;\nfn main()->i32{let s=\"😀\"; math::twice(21)}";
    fs::write(&file, src).unwrap();
    let cli = driver()
        .arg("query")
        .arg(&file)
        .args(["--at", "2:34", "--json"])
        .output()
        .unwrap();
    assert!(cli.status.success());
    let symbols: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(symbols[0]["name"], "twice");
    let uri = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        file.to_string_lossy()
            .replace('\\', "/")
            .replace(' ', "%20")
            .replace('读', "%E8%AF%BB")
    );
    let mut child = driver()
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut send = |msg: Value| {
        let mut msg = msg;
        msg["jsonrpc"] = json!("2.0");
        let text = msg.to_string();
        write!(input, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        input.flush().unwrap();
    };
    let mut read = || {
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        let size = line
            .trim()
            .strip_prefix("Content-Length: ")
            .unwrap()
            .parse()
            .unwrap();
        line.clear();
        output.read_line(&mut line).unwrap();
        assert_eq!(line, "\r\n");
        let mut data = vec![0; size];
        output.read_exact(&mut data).unwrap();
        serde_json::from_slice::<Value>(&data).unwrap()
    };
    send(json!({"id":0,"method":"initialize","params":{}}));
    let init = read();
    let caps = &init["result"]["capabilities"];
    assert_eq!(caps["hoverProvider"], true);
    assert_eq!(caps["documentFormattingProvider"], true);
    assert_eq!(caps["positionEncoding"], "utf-16");
    assert_eq!(caps["textDocumentSync"], 1);
    send(json!({"method":"initialized","params":{}}));
    send(
        json!({"method":"textDocument/didOpen","params":{"textDocument":{"uri":uri,"languageId":"deox","text":src,"version":1}}}),
    );
    assert_eq!(read()["params"]["diagnostics"], json!([]));
    let pos = json!({"textDocument":{"uri":uri},"position":{"line":1,"character":35}});
    send(json!({"id":1,"method":"textDocument/definition","params":pos}));
    let def = read();
    assert!(def["result"]["uri"].as_str().unwrap().contains("%E8%AF%BB"));
    assert_eq!(def["result"]["range"], symbols[0]["range"]);
    assert!(def["result"]["uri"].as_str().unwrap().ends_with("/math.dx"));
    send(json!({"id":"hover","method":"textDocument/hover","params":pos}));
    assert_eq!(read()["result"]["contents"]["value"], symbols[0]["detail"]);
    send(json!({"id":3,"method":"textDocument/documentSymbol","params":pos}));
    assert_eq!(read()["result"][0]["name"], "main");
    send(json!({"id":6,"method":"textDocument/hover","params":{}}));
    assert_eq!(read()["error"]["code"], -32602);
    send(json!({"id":7,"method":"textDocument/doesNotExist","params":{}}));
    assert_eq!(read()["error"]["code"], -32601);
    // An out-of-order update must not replace the current buffer or issue diagnostics.
    send(
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":0},"contentChanges":[{"text":"bad"}]}}),
    );
    send(
        json!({"id":8,"method":"textDocument/formatting","params":{"textDocument":{"uri":uri},"options":{"tabSize":4,"insertSpaces":true}}}),
    );
    let edits = read();
    assert_eq!(edits["id"], 8, "{edits}");
    assert_eq!(
        edits["result"][0]["newText"],
        deox_fmt::format(src).unwrap()
    );
    assert_eq!(
        edits["result"][0]["range"]["end"],
        json!({"line":1,"character":src.lines().last().unwrap().encode_utf16().count()})
    );
    let partial = "import app::math;\nfn main()->i32{math::";
    send(
        json!({"method":"textDocument/didChange","params":{"textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":partial}]}}),
    );
    let update = read();
    assert_eq!(update["params"]["version"], 2);
    assert!(
        !update["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    send(
        json!({"id":4,"method":"textDocument/completion","params":{"textDocument":{"uri":uri},"position":{"line":1,"character":21}}}),
    );
    let result = read();
    assert_eq!(result["result"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["result"][0]["label"], "twice");
    send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri}}}));
    assert_eq!(read()["params"]["diagnostics"], json!([]));
    send(json!({"id":5,"method":"shutdown"}));
    assert_eq!(read()["id"], 5);
    send(json!({"method":"exit"}));
    assert!(child.wait().unwrap().success());
    assert_eq!(fs::read_to_string(file).unwrap(), src);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_import_still_allows_browsing_the_current_module() {
    let mut child = driver()
        .args(["query", "unsaved.dx", "--stdin", "--json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"import app::not_installed;\npub fn read()->i32{not_installed::value()}")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let symbols: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(symbols[0]["name"], "read");
    assert_eq!(
        symbols[0]["range"]["start"],
        json!({"line":1,"character":7})
    );
}

#[test]
fn check_reports_independent_body_errors_in_source_order() {
    let source = "fn a()->i32 { missing }\nfn b()->i32 { true }\nfn main()->i32 { a()+b()+oops }";
    for json in [true, false] {
        let mut command = driver();
        command.args(["check", "main.dx", "--stdin"]);
        if json {
            command.arg("--json");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(source.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(!out.status.success());
        if json {
            let data: Value = serde_json::from_slice(&out.stdout).unwrap();
            let errors = data["diagnostics"].as_array().unwrap();
            assert_eq!(errors.len(), 3);
            for (i, e) in errors.iter().enumerate() {
                assert_eq!(e["range"]["start"]["line"], i);
            }
            assert_eq!(errors[1]["code"], "E0109");
            assert!(errors[0]["help"].as_str().unwrap().contains("let"));
        } else {
            let text = String::from_utf8(out.stderr).unwrap();
            assert_eq!(text.matches("E0102").count(), 2);
            assert!(text.contains("E0109"));
            assert!(!text.contains('\x1b'));
        }
    }
}
