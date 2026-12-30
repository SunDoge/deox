//! A native SDK. No hand-written C wrappers or declarations.
use deox_ffi as deox;
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

#[deox::export]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[deox::export]
pub enum InputError {
    Empty,
    Invalid,
}

#[deox::export]
pub fn translate(point: &mut Point, by: Point) -> Point {
    point.x += by.x;
    point.y += by.y;
    *point
}

#[deox::export]
pub fn parse_count(text: &str) -> Result<u32, InputError> {
    if text.is_empty() {
        return Err(InputError::Empty);
    }
    text.parse().map_err(|_| InputError::Invalid)
}

#[deox::export]
pub fn title(text: &str) -> String {
    text.trim().to_uppercase()
}

#[deox::export]
pub fn reverse(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().rev().copied().collect()
}

#[deox::export]
pub fn bump(values: &mut [i32]) {
    for value in values {
        *value += 1;
    }
}

#[deox::export]
pub fn first(values: &[i32]) -> Option<i32> {
    values.first().copied()
}

static DROPS: AtomicU32 = AtomicU32::new(0);

#[deox::export]
pub fn dropped() -> u32 {
    DROPS.load(Ordering::Relaxed)
}

#[deox::export]
pub struct Counter(i32);

impl Drop for Counter {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

#[deox::export]
impl Counter {
    pub fn new(start: i32) -> Self {
        Counter(start)
    }
    pub fn add(&mut self, delta: i32) {
        self.0 += delta;
    }
    pub fn value(&self) -> i32 {
        self.0
    }
}

#[deox::export]
pub fn shared_counter(start: i32) -> Arc<Counter> {
    Arc::new(Counter(start))
}

#[deox::export]
pub trait Operation {
    fn apply(&self, value: i32) -> i32;
}

struct Offset(i32);
impl Operation for Offset {
    fn apply(&self, value: i32) -> i32 {
        self.0 + value
    }
}

#[deox::export]
pub fn offset(by: i32) -> Box<dyn Operation> {
    Box::new(Offset(by))
}

#[deox::export]
pub fn visit(values: &[i32], f: &mut dyn FnMut(i32) -> i32) -> i32 {
    values.iter().copied().map(f).sum()
}

#[cfg(feature = "async")]
mod asynchronous;

#[deox::export]
pub fn rotate(mut points: Vec<Point>) -> Vec<Point> {
    points.reverse();
    points
}

#[deox::export]
pub fn require(ready: bool) -> Result<(), InputError> {
    if ready {
        Ok(())
    } else {
        Err(InputError::Invalid)
    }
}

#[deox::export]
pub fn is_empty(error: InputError) -> bool {
    matches!(error, InputError::Empty)
}

#[deox::export]
pub fn notify(point: &Point, f: &dyn Fn(i32)) {
    f(point.x + point.y);
}

#[deox::export]
pub fn retain(counter: Arc<Counter>) -> Arc<Counter> {
    counter
}
