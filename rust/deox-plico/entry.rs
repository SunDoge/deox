// Only this small object depends on the application's generated bindings.
// It is linked directly with the Deox archive and the prebuilt Rust host.
#![no_std]
#[path = "src/abi.rs"]
mod abi;
#[allow(dead_code)]
mod dx {
    include!(env!("DEOX_BINDINGS"));
}

#[cfg(feature = "preview")]
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    use abi::Key;
    use dx::__deox_persist::State;
    unsafe extern "C" {
        fn deox_plico_preview_v1(update: abi::Update, keys: *const Key, count: usize) -> i32;
    }
    let mut keys = [Key {
        data: core::ptr::null(),
        len: 0,
    }; State.len()];
    for (key, name) in keys.iter_mut().zip(State) {
        *key = Key {
            data: name.as_ptr(),
            len: name.len(),
        };
    }
    // The table lives for this call and its strings have static storage.
    unsafe { deox_plico_preview_v1(dx::deox_ui, keys.as_ptr(), keys.len()) }
}

#[cfg(not(feature = "preview"))]
#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    const _: () = assert!(core::mem::align_of::<dx::State>() <= core::mem::align_of::<u64>());
    unsafe extern "C" {
        fn deox_plico_native_v1(update: abi::Update, size: usize) -> i32;
    }
    unsafe extern "C" fn update(action: u32, state: *mut u8, out: *mut u8, cap: usize) -> usize {
        // The host allocates zeroed, u64-aligned storage of the requested size.
        unsafe { dx::deox_native(action, state.cast::<dx::State>(), out, cap) }
    }
    unsafe { deox_plico_native_v1(update, core::mem::size_of::<dx::State>()) }
}
