unsafe extern "C" {
    fn parse32(ptr: *const u8, n: usize) -> u32;
    fn parse64(ptr: *const u8, n: usize) -> u64;
}
fn check(s: &str) {
    let (a, b) = unsafe { (parse32(s.as_ptr(), s.len()), parse64(s.as_ptr(), s.len())) };
    let p = s
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .map(f32::to_bits)
        .unwrap_or(u32::MAX);
    let q = s
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .map(f64::to_bits)
        .unwrap_or(u64::MAX);
    assert_eq!(a, p, "f32 {s}");
    assert_eq!(b, q, "f64 {s}");
}
fn main() {
    for s in [
        "",
        "-",
        "+",
        "-000e4000",
        "-.",
        "1.e2",
        "+.00003",
        "+1.2e-",
        "1e+-2",
        "1e1000",
        "1e-1000",
        "1.0000000596046447753906251",
        "1.7976931348623157e308",
        "3.4028234663852886e+38",
        "-2.4703282292062327e-324",
        "1e-320",
    ] {
        check(s)
    }
    check(&format!("1.000000059604644775390625{}1", "0".repeat(1000)));
    check(&format!("-0.{}1e1001", "0".repeat(1000)));
    let mut seed = 1234u64;
    for i in 0..2048 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let n = f64::from_bits(seed);
        if n.is_finite() {
            check(&n.to_string());
            check(&format!("{n:.31e}"));
        }
        let m = f32::from_bits(seed as u32);
        if m.is_finite() {
            check(&format!("{m:.12e}"));
        }
        check(&format!("{}e{}", seed, i % 678 - 356));
    }
}
