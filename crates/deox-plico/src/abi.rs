// Shared with the small, separately compiled entry point. Do not expose Rust
// references, trait objects or Rust-layout records across this boundary.
#[cfg(feature = "preview")]
pub type Update = unsafe extern "C" fn(u32, *const u8, usize, *mut u8, usize) -> usize;

#[cfg(feature = "preview")]
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Key {
    pub data: *const u8,
    pub len: usize,
}

#[cfg(not(feature = "preview"))]
pub type Update = unsafe extern "C" fn(u32, *mut u8, *mut u8, usize) -> usize;
