use super::*;
use futures_core::Stream;
use std::pin::Pin;
use std::task::{Context, Poll};

#[deox::export]
pub async fn lookup(name: String) -> Result<String, InputError> {
    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    if name.is_empty() {
        Err(InputError::Empty)
    } else {
        Ok(name.to_uppercase())
    }
}

struct Sequence(i32);
impl Stream for Sequence {
    type Item = i32;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<i32>> {
        self.0 += 1;
        if self.0 % 2 != 0 {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready((self.0 <= 6).then_some(self.0 / 2))
    }
}

#[deox::export]
pub fn sequence() -> impl Stream<Item = i32> {
    Sequence(0)
}

#[deox::export]
impl Counter {
    pub async fn add_later(&mut self, by: i32) -> i32 {
        tokio::task::yield_now().await;
        self.add(by);
        self.value()
    }
}

#[deox::export]
pub async fn wait_forever(counter: Arc<Counter>) -> i32 {
    std::future::pending::<()>().await;
    counter.value()
}
