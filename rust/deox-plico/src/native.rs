//! A native build links the same view and update functions without Wasmtime.
use crate::frame::{CAPACITY, Frame};

mod dx {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

pub struct Guest {
    state: dx::State,
    output: Vec<u8>,
}

impl Guest {
    pub fn new() -> Self {
        // Deox only admits scalars, fixed arrays and nested plain records in
        // repr(C) exports. The all-zero bit pattern is valid for each field.
        Self {
            state: unsafe { std::mem::zeroed() },
            output: vec![0; CAPACITY],
        }
    }

    pub fn update(&mut self, action: u32, _previous: &[u8]) -> Result<Frame, String> {
        // Both exclusive borrows are disjoint and end when the Deox call returns.
        let len = unsafe {
            dx::deox_native(
                action,
                &mut self.state,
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
