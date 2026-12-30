//! Keep futures and streams on the Rust executor. Only the request ID and
//! a one-shot completion token pass through std::task's i64 result slot.
use crate::__private::{Checked, Invalid, get, guarded, insert, take};
use futures_core::Stream;
use std::{
    future::poll_fn,
    pin::Pin,
    task::{Context, Poll},
};

// A Rust future may panic on poll or when cancelled. Both happen inside
// deox-async's C entry points and must not unwind through those frames.
struct Request<F>(Option<Pin<Box<F>>>);

impl<T: 'static, F: Future<Output = Checked<T>>> Future for Request<F> {
    type Output = i64;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<i64> {
        let future = self.0.as_mut().expect("live request");
        let value = match guarded(|| future.as_mut().poll(cx)) {
            Ok(Poll::Pending) => return Poll::Pending,
            Ok(Poll::Ready(v)) => v,
            Err(e) => Err(e),
        };
        Poll::Ready(insert(value) as i64)
    }
}

impl<F> Drop for Request<F> {
    fn drop(&mut self) {
        let _ = guarded(|| drop(self.0.take()));
    }
}

pub fn start<T: 'static>(future: impl Future<Output = Checked<T>> + 'static) -> u64 {
    deox_async::register(Request(Some(Box::pin(future))))
}

pub fn finish<T: 'static>(token: i64) -> Checked<T> {
    take::<Checked<T>>(token as u64)?
}

pub struct Items<T> {
    stream: Pin<Box<dyn Stream<Item = T>>>,
    done: bool,
}

pub fn items<T: 'static>(stream: impl Stream<Item = T> + 'static) -> u64 {
    insert(Items {
        stream: Box::pin(stream),
        done: false,
    })
}

pub fn next<T: 'static>(id: u64) -> Checked<u64> {
    let state = get::<Items<T>>(id)?;
    Ok(start(read(state)))
}

// Hold the exclusive borrow through Pending. A second task must never
// replace the first task's waker. Cancellation releases the borrow.
#[allow(clippy::await_holding_refcell_ref)]
async fn read<T>(state: std::rc::Rc<std::cell::RefCell<Items<T>>>) -> Checked<Option<T>> {
    let mut state = state.try_borrow_mut().map_err(|_| Invalid)?;
    if state.done {
        return Ok(None);
    }
    let item = poll_fn(|cx| state.stream.as_mut().poll_next(cx)).await;
    state.done = item.is_none();
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::__private::release;
    use std::task::Waker;

    struct Sequence(u8);
    impl Stream for Sequence {
        type Item = String;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<String>> {
            self.0 += 1;
            match self.0 {
                1 => {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
                2 => Poll::Ready(Some("abc".to_owned())),
                3 => Poll::Ready(None),
                _ => panic!("read after end"),
            }
        }
    }

    #[test]
    fn next_excludes_competing_readers_until_cancel_and_fuses_after_end() {
        let mut cx = Context::from_waker(Waker::noop());
        let id = items(Sequence(0));
        let request = || Box::pin(read(get::<Items<String>>(id).unwrap()));
        let mut first = request();
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(
            request().as_mut().poll(&mut cx),
            Poll::Ready(Err(_))
        ));
        drop(first);
        assert!(matches!(request().as_mut().poll(&mut cx),Poll::Ready(Ok(Some(s))) if s=="abc"));
        for _ in 0..2 {
            assert!(matches!(
                request().as_mut().poll(&mut cx),
                Poll::Ready(Ok(None))
            ));
        }
        release::<Items<String>>(id).unwrap();
        assert!(next::<String>(id).is_err());
    }

    #[test]
    fn completion_is_typed_and_one_shot() {
        let mut cx = Context::from_waker(Waker::noop());
        let mut task = Request(Some(Box::pin(async { Ok(String::from("42")) })));
        let Poll::Ready(token) = Pin::new(&mut task).poll(&mut cx) else {
            panic!()
        };
        assert!(finish::<u32>(token).is_err());
        assert_eq!(finish::<String>(token).unwrap(), "42");
        assert!(finish::<String>(token).is_err());
    }

    #[test]
    fn panics_during_poll_and_cancellation_are_contained() {
        let mut cx = Context::from_waker(Waker::noop());
        let mut task = Request(Some(Box::pin(std::future::poll_fn(
            |_| -> Poll<Checked<u32>> { panic!("poll") },
        ))));
        let Poll::Ready(token) = Pin::new(&mut task).poll(&mut cx) else {
            panic!()
        };
        assert!(finish::<u32>(token).is_err());
        struct Panics;
        impl Drop for Panics {
            fn drop(&mut self) {
                panic!("cancel")
            }
        }
        let resource = Panics;
        let task = Request(Some(Box::pin(async move { drop(resource) })));
        drop(task);
    }
}
