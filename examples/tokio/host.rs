mod network;
use std::{
    future::{Future, poll_fn},
    pin::pin,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{task, time};

#[allow(dead_code)]
mod dx {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

static JOB_DROPS: AtomicUsize = AtomicUsize::new(0);

#[unsafe(no_mangle)]
extern "C" fn drop_job() {
    JOB_DROPS.fetch_add(1, Relaxed);
}

static POLLS: AtomicUsize = AtomicUsize::new(0);
static DROPS: AtomicUsize = AtomicUsize::new(0);

struct Watch;
impl Drop for Watch {
    fn drop(&mut self) {
        DROPS.fetch_add(1, Relaxed);
    }
}

const _: dx::timer_after = timer_after;

#[unsafe(no_mangle)]
extern "C" fn timer_after(ms: u64) -> u64 {
    let watch = Watch;
    deox_async::register(async move {
        let _watch = watch;
        let mut timer = pin!(time::sleep(Duration::from_millis(ms)));
        poll_fn(|cx| {
            POLLS.fetch_add(1, Relaxed);
            timer.as_mut().poll(cx)
        })
        .await;
        2
    })
}

async fn exercise() {
    assert_eq!(unsafe { dx::compute(40) }.await, 42);
    assert_eq!(unsafe { dx::discard_job() }, 0);
    assert_eq!(JOB_DROPS.load(Relaxed), 1);
    println!("blocking pool and cancellation before dispatch passed");
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    for cancel in [false, true] {
        let pending =
            task::spawn_local(unsafe { dx::receive(listener.local_addr().unwrap().port()) });
        let (mut stream, _) = listener.accept().await.unwrap();
        assert!(!pending.is_finished());
        if cancel {
            pending.abort();
            assert!(pending.await.unwrap_err().is_cancelled());
        } else {
            stream.write_all(&[42]).await.unwrap();
            assert_eq!(pending.await.unwrap(), 42);
            let mut reply = [0];
            stream.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply, [42]);
        }
        assert_eq!(stream.read(&mut [0]).await.unwrap(), 0);
    }
    println!("TCP wake and cancellation passed");

    // The constructor is lazy. Cancelling before poll starts no timer.
    drop(unsafe { dx::update(60_000, 0) });
    assert_eq!(DROPS.load(Relaxed), 0);

    let start = Instant::now();
    // SAFETY: the statically linked app and its host services are live on
    // this local executor for both execution and cancellation.
    let answer = task::spawn_local(unsafe { dx::update(15, 40) })
        .await
        .unwrap();
    assert_eq!(answer, 42);
    assert!(start.elapsed() >= Duration::from_millis(14));
    let completed = POLLS.load(Relaxed);
    assert_eq!(completed, 2, "only poll on start and timer wake");
    assert_eq!(DROPS.load(Relaxed), 1);

    let pending = task::spawn_local(unsafe { dx::update(60_000, 0) });
    while POLLS.load(Relaxed) == completed {
        task::yield_now().await;
    }
    time::sleep(Duration::from_millis(10)).await;
    let parked = POLLS.load(Relaxed) - completed;
    assert_eq!(parked, 1, "a parked request should not self-wake");
    pending.abort();
    assert!(pending.await.unwrap_err().is_cancelled());
    assert_eq!(DROPS.load(Relaxed), 2, "cancel dropped the pending timer");
    println!("answer={answer}, timer polls={completed}, parked polls={parked}, dropped=2");

    let before = POLLS.load(Relaxed);
    assert_eq!(unsafe { dx::race(15) }.await, 42);
    assert_eq!(
        POLLS.load(Relaxed) - before,
        4,
        "one start and one wake per timer"
    );
    assert_eq!(DROPS.load(Relaxed), 4, "winner and loser released");
    assert_eq!(unsafe { dx::mixed() }.await, 42);
    assert_eq!(
        DROPS.load(Relaxed),
        5,
        "cooperative wake beats parked timer"
    );

    let before = POLLS.load(Relaxed);
    let both = task::spawn_local(unsafe { dx::race(60_000) });
    while POLLS.load(Relaxed) == before {
        task::yield_now().await;
    }
    time::sleep(Duration::from_millis(10)).await;
    assert_eq!(
        POLLS.load(Relaxed) - before,
        2,
        "select must park without spinning"
    );
    both.abort();
    assert!(both.await.unwrap_err().is_cancelled());
    assert_eq!(
        DROPS.load(Relaxed),
        7,
        "parent cancellation releases both timers"
    );
    println!("select wake, park and cancellation passed");
}

fn main() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .enable_io()
        .build()
        .unwrap();
    task::LocalSet::new().block_on(&runtime, async {
        time::timeout(Duration::from_secs(5), exercise())
            .await
            .expect("missing wake");
    });
}

// Only the owned closure crosses threads. The Deox frame and request
// registry stay on this LocalSet.
#[unsafe(no_mangle)]
unsafe extern "C" fn dx_task_blocking(
    context: *mut (),
    invoke: unsafe extern "C" fn(*mut (), u8) -> i64,
) -> u64 {
    let job = unsafe { deox_async::BlockingJob::from_raw(context, invoke) };
    deox_async::register(async move {
        let pending = task::spawn_blocking(move || job.run());
        pending.await.expect("blocking worker stopped")
    })
}
