#[path = "../ffi/deox.rs"]
mod deox;

fn main() {
    deox::compile("src/main.dx", "relay_app");
}
