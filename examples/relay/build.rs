#[path = "../ffi/deox.rs"]
mod deox;

fn main() {
    println!("cargo::rerun-if-env-changed=RELAY_BINDINGS");
    if cfg!(feature = "preview")
        && let Some(path) = std::env::var_os("RELAY_BINDINGS")
    {
        println!("cargo::rerun-if-changed={}", path.to_string_lossy());
        std::fs::copy(
            path,
            std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("bindings.rs"),
        )
        .unwrap();
    } else {
        deox::compile("src/main.dx", "relay_app");
        // Cargo passes rustc-link-lib only to the library when both targets exist.
        println!(
            "cargo::rustc-link-arg-bin=relay={}/librelay_app.a",
            std::env::var("OUT_DIR").unwrap()
        );
    }
}
