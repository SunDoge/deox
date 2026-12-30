#[path = "../ffi/deox.rs"]
mod deox;

fn main() {
    deox::compile("app.dx", "dxapp");
}
