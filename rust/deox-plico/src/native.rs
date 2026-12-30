//! Native hosts have no build-time dependency on a Deox program. The
//! separately linked entry point supplies a type-checked callback at startup.
use crate::{
    abi::Update,
    frame::{CAPACITY, Frame},
};

pub struct Guest {
    #[cfg(feature = "preview")]
    pub keys: Vec<&'static str>,
    #[cfg(not(feature = "preview"))]
    state: Vec<u64>,
    update: Update,
    output: Vec<u8>,
}

impl Guest {
    pub fn update(&mut self, action: u32, _previous: &[u8]) -> Result<Frame, String> {
        #[cfg(feature = "preview")]
        // The previous snapshot and the output are disjoint, host-owned slices.
        let len = unsafe {
            (self.update)(
                action,
                _previous.as_ptr(),
                _previous.len(),
                self.output.as_mut_ptr(),
                self.output.len(),
            )
        };
        #[cfg(not(feature = "preview"))]
        let len = unsafe {
            (self.update)(
                action,
                self.state.as_mut_ptr().cast(),
                self.output.as_mut_ptr(),
                self.output.len(),
            )
        };
        let bytes = self
            .output
            .get(..len)
            .ok_or("invalid native reply length")?;
        Frame::decode(bytes).map_err(String::from)
    }
}

fn launch(guest: Guest) -> i32 {
    match crate::run(guest) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

/// # Safety
/// The callback must implement the preview ABI. Each key in the borrowed
/// table points at a static UTF-8 string in the linked application.
#[cfg(feature = "preview")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn deox_plico_preview_v1(
    update: Update,
    keys: *const crate::abi::Key,
    count: usize,
) -> i32 {
    let mut fields = Vec::with_capacity(count);
    for key in unsafe { std::slice::from_raw_parts(keys, count) } {
        let bytes = unsafe { std::slice::from_raw_parts(key.data, key.len) };
        let Ok(name) = std::str::from_utf8(bytes) else {
            eprintln!("invalid Deox state key");
            return 1;
        };
        fields.push(name);
    }
    launch(Guest {
        keys: fields,
        update,
        output: vec![0; CAPACITY],
    })
}

/// # Safety
/// The callback must implement the native ABI and accept a zero-initialized
/// state of size bytes, with alignment no greater than that of u64.
#[cfg(not(feature = "preview"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn deox_plico_native_v1(update: Update, size: usize) -> i32 {
    launch(Guest {
        state: vec![0; size.div_ceil(size_of::<u64>())],
        update,
        output: vec![0; CAPACITY],
    })
}
