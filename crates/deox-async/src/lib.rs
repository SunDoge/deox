//! Local executor adapter for Deox's generated async bindings.
//! Rust owns the storage. Deox owns the state machine and its drop glue.
//! No executor, Rust trait object or waker crosses the C ABI.
use std::{
    alloc::{Layout, alloc_zeroed, dealloc, handle_alloc_error},
    cell::RefCell,
    collections::HashMap,
    future::Future,
    marker::PhantomData,
    mem::MaybeUninit,
    pin::Pin,
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll, Waker},
};

type Step = unsafe extern "C" fn(*mut u8, *mut u8) -> u8;
type Destroy = unsafe extern "C" fn(*mut u8);

/// A movable owner of a stationary, thread-local Deox coroutine.
/// The NonNull field keeps the task !Send and !Sync even for scalar outputs.
#[must_use = "a Deox task only runs while polled"]
pub struct Task<T> {
    frame: NonNull<u8>,
    layout: Layout,
    step: Step,
    destroy: Destroy,
    output: PhantomData<fn() -> T>,
}

impl<T> Task<T> {
    /// Used by generated bindings for an exported async function.
    ///
    /// # Safety
    /// All functions must describe the same frame. 'init' must initialize
    /// without unwinding. 'step' must write a valid scalar T on status 1
    /// (or no bytes for unit). The pointers may only be retained as part of
    /// the initialized frame up to 'destroy', never by a detached operation.
    pub unsafe fn new(
        layout: unsafe extern "C" fn(*mut usize) -> usize,
        init: impl FnOnce(*mut u8),
        step: Step,
        destroy: Destroy,
    ) -> Self {
        let mut align = 0;
        // SAFETY: layout writes to a live usize supplied by this caller.
        let size = unsafe { layout(&mut align) };
        assert!(size > 0, "empty Deox frame");
        let layout = Layout::from_size_align(size, align).expect("invalid Deox frame layout");
        // SAFETY: the layout was checked above. No frame contents are read before init.
        let frame = NonNull::new(unsafe { alloc_zeroed(layout) })
            .unwrap_or_else(|| handle_alloc_error(layout));
        init(frame.as_ptr());
        Self {
            frame,
            layout,
            step,
            destroy,
            output: PhantomData,
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Waker>> = const {RefCell::new(None)};
}

struct Restore(Option<Waker>);
impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

impl<T> Future for Task<T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut out = MaybeUninit::<T>::uninit();
        let status = {
            // Restore the outer task when a host future polls a nested Deox task.
            let _guard = Restore(CURRENT.replace(Some(cx.waker().clone())));
            // SAFETY: the initialized frame is exclusively polled in place.
            unsafe { (self.step)(self.frame.as_ptr(), out.as_mut_ptr().cast()) }
        };
        match status {
            0 => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            // SAFETY: Ready is the only status where step initializes the output.
            1 => Poll::Ready(unsafe { out.assume_init() }),
            2 => Poll::Pending,
            _ => panic!("invalid Deox poll status {status}"),
        }
    }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        // SAFETY: destroy runs exactly once and can read the live frame
        // while cancelling child tasks. Free with the original layout.
        unsafe {
            (self.destroy)(self.frame.as_ptr());
            dealloc(self.frame.as_ptr(), self.layout);
        }
    }
}

type Request = Pin<Box<dyn Future<Output = i64>>>;
thread_local! {
    static REQUESTS: RefCell<HashMap<u64, Request>> = RefCell::new(HashMap::new());
}

/// Transfer a local Rust future to std::task. Return the token directly to
/// task::from_host on this thread. The transfer does not spawn a detached task.
/// The future and its destructor must not panic across the C boundary.
pub fn register(future: impl Future<Output = i64> + 'static) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .expect("Deox task token exhausted");
    REQUESTS.with_borrow_mut(|table| table.insert(id, Box::pin(future)));
    id
}

// Remove under a short borrow. Both poll and drop can themselves call into
// Deox or register another host operation.
fn take(id: u64) -> Option<Request> {
    REQUESTS
        .try_with(|table| table.borrow_mut().remove(&id))
        .ok()
        .flatten()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn dx_task_poll(id: u64, out: *mut i64) -> u8 {
    let Some(waker) = CURRENT.with_borrow(Clone::clone) else {
        return 2;
    };
    let Some(mut request) = take(id) else {
        return 2;
    };
    match request.as_mut().poll(&mut Context::from_waker(&waker)) {
        Poll::Pending => {
            REQUESTS.with_borrow_mut(|table| table.insert(id, request));
            0
        }
        Poll::Ready(value) => {
            // SAFETY: std::task passes a unique live &mut i64 for this call.
            unsafe { out.write(value) };
            1
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn dx_task_release(id: u64) {
    drop(take(id));
}

/// A one-shot Deox closure transferred to a host blocking pool.
/// The callback receives 1 to run and destroy, or 0 to destroy without running.
pub struct BlockingJob {
    context: NonNull<()>,
    invoke: unsafe extern "C" fn(*mut (), u8) -> i64,
}

// SAFETY: from_raw requires exclusive ownership and thread-transferable
// captures. The callback consumes that ownership on exactly one path.
unsafe impl Send for BlockingJob {}

impl BlockingJob {
    /// # Safety
    /// The context must be the unique live allocation for this callback.
    /// Both callback modes must be valid on any worker, including after the
    /// parent future is cancelled. The code must remain loaded until drop.
    pub unsafe fn from_raw(
        context: *mut (),
        invoke: unsafe extern "C" fn(*mut (), u8) -> i64,
    ) -> Self {
        Self {
            context: NonNull::new(context).expect("missing job"),
            invoke,
        }
    }

    pub fn run(self) -> i64 {
        let job = std::mem::ManuallyDrop::new(self);
        // SAFETY: ownership passes to the callback instead of Drop.
        unsafe { (job.invoke)(job.context.as_ptr(), 1) }
    }
}
impl Drop for BlockingJob {
    fn drop(&mut self) {
        // SAFETY: run consumes self and suppresses this path.
        unsafe {
            (self.invoke)(self.context.as_ptr(), 0);
        }
    }
}
