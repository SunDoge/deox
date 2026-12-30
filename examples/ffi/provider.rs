#[unsafe(no_mangle)]
pub extern "C" fn rust_accept(value: u8) -> bool {
    value == 255
}
