mod dx {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

const _: dx::rust_sum = rust_sum;

#[unsafe(no_mangle)]
unsafe extern "C" fn rust_sum(data: *const u8, len: usize) -> i32 {
    // dx_update forwards the caller's live slice for this call only.
    unsafe { std::slice::from_raw_parts(data, len) }
        .iter()
        .map(|&x| i32::from(x))
        .sum()
}

fn main() {
    let mut view = dx::Viewport {
        zoom: 2.0,
        elapsed: 0.5,
        frame: -2,
        color: 0,
    };
    unsafe { assert_eq!(dx::dx_zoom(&mut view, 1.25, 0.75, u32::MAX), -1) }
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
    // The buffer stays live and does not overlap the exclusive sample.
    unsafe {
        dx::dx_update(&mut sample, bytes.as_ptr(), bytes.len());
        assert_eq!(dx::dx_first(bytes.as_ptr(), bytes.len(), true), 5);
        assert_eq!(dx::dx_first(bytes.as_ptr(), 0, false), 0);
    }
    assert_eq!((sample.tag, sample.value, sample.count), (255, 42, 2));
}
