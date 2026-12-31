extern crate alloc;
#[allow(dead_code)]
mod range;

unsafe extern "C" {
    fn getchar() -> i32;
    fn putchar(c: i32) -> i32;
}

fn next(x: u32) -> u32 {
    (x * 251 + 17) % 65521
}
fn usage(x: u32) -> u32 {
    x % 7 + 1
}
fn mix(h: u32, s: &std::ops::Range<u32>, value: u32) -> u32 {
    (h << 5) ^ (h >> 27) ^ (s.start << 16) ^ (s.end << 8) ^ value
}
fn emit(s: &std::ops::Range<u32>, value: u32) {
    unsafe {
        putchar(s.start as i32);
        putchar(s.end as i32);
        putchar(value as i32);
    }
}

fn main() {
    let (mut x, width, blocks) = unsafe { (getchar() as u32, getchar() as u32, getchar() as u32) };
    assert!(width > 0 && width <= 128);
    let trace_all = blocks == 0;
    let steps = if trace_all { 128 } else { blocks * 4096 };
    let mut tracker = range::RangedStates::from_range(40..56, 0);
    let mut hash = 0;
    for _ in 0..steps {
        x = next(x);
        let start = x % 128;
        x = next(x);
        let end = (start + 1 + x % width).min(128);
        x = next(x);
        let state = usage(x);
        for (s, old) in tracker.isolate(&(start..end), 0) {
            if trace_all {
                emit(s, *old);
            }
            hash = mix(hash, s, *old);
            *old = state;
        }
        if trace_all {
            unsafe {
                putchar(255);
            }
        }
        tracker.coalesce();
        for (s, &value) in tracker.iter_filter(&(start / 2..end)) {
            if trace_all {
                emit(&s, value);
            }
            hash = mix(hash, &s, value);
        }
        if trace_all {
            unsafe {
                putchar(255);
            }
            for (s, value) in tracker.iter() {
                emit(s, *value);
            }
            unsafe {
                putchar(255);
            }
        }
    }
    for byte in hash.to_le_bytes() {
        unsafe {
            putchar(byte.into());
        }
    }
}
