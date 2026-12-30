//! A single Tokio executor drives Deox and the linked Rust SDK.
#[allow(dead_code)]
mod dx {
    include!(env!("DEOX_BINDINGS"));
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        assert_eq!(desk::dropped(), 0);
        // SAFETY: generated bindings match the linked Deox static library.
        assert_eq!(unsafe { dx::run() }.await, 42);
        assert_eq!(desk::dropped(), 1);
        // Poll once, then cancel while the Rust future retains a shared object.
        let mut task = Box::pin(unsafe { dx::cancel() });
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert_eq!(desk::dropped(), 1);
        drop(task);
        assert_eq!(desk::dropped(), 2);
        println!("Tokio -> Deox -> Rust future + stream -> 42, cancellation released the Arc");
    });
}
