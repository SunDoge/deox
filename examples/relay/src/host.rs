// The preview host imports the Deox entry points from the executable.
#[cfg(feature = "preview")]
#[path = "main.rs"]
mod app;

#[cfg(feature = "preview")]
#[unsafe(no_mangle)]
pub extern "C" fn relay_main() -> i32 {
    match app::main() {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("{err}");
            1
        }
    }
}
