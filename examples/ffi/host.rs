mod dx {
    mod raw {
        include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
    }
    pub use raw::{Sample, Viewport, rust_sum};

    impl Sample {
        pub fn update(&mut self, data: &[u8]) {
            // dx_update borrows both arguments only for this call.
            unsafe { raw::dx_update(self, data.as_ptr(), data.len()) }
        }
    }

    impl Viewport {
        pub fn zoom_by(&mut self, factor: f32, dt: f64, color: u32) -> i64 {
            // dx_zoom mutates the viewport without retaining its address.
            unsafe { raw::dx_zoom(self, factor, dt, color) }
        }
    }

    pub fn first(data: &[u8]) -> Option<u8> {
        // dx_first reads index zero only when enabled.
        let enabled = !data.is_empty();
        let byte = unsafe { raw::dx_first(data.as_ptr(), data.len(), enabled) };
        enabled.then_some(byte)
    }
}

const _: dx::rust_sum = rust_sum;

#[unsafe(no_mangle)]
unsafe extern "C" fn rust_sum(data: *const u8, len: usize) -> i32 {
    // dx_update forwards the caller's live slice for this call only.
    unsafe { std::slice::from_raw_parts(data, len) }
        .iter()
        .map(|&x| i32::from(x))
        .fold(0, i32::wrapping_add)
}

fn main() {
    let mut view = dx::Viewport {
        zoom: 2.0,
        elapsed: 0.5,
        frame: -2,
        color: 0,
    };
    assert_eq!(view.zoom_by(1.25, 0.75, u32::MAX), -1);
    assert_eq!(
        (view.zoom, view.elapsed, view.frame, view.color),
        (2.5, 1.25, -1, u32::MAX)
    );
    let mut sample = dx::Sample {
        tag: 255,
        value: 30,
        count: 0,
    };
    let bytes = [5u8, 7];
    sample.update(&bytes);
    assert_eq!(dx::first(&bytes), Some(5));
    assert_eq!(dx::first(&[0]), Some(0));
    assert_eq!(dx::first(&[]), None);
    assert_eq!((sample.tag, sample.value, sample.count), (255, 42, 2));
}
