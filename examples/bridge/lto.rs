//! The same SDK that supplied the metadata is linked into this Rust host.
extern crate desk;

#[allow(dead_code)]
mod dx {
    include!(env!("DEOX_BINDINGS"));
}

fn main() {
    // SAFETY: the build links the Deox object that generated these bindings.
    assert_eq!(unsafe { dx::answer(41) }, 42);
}
