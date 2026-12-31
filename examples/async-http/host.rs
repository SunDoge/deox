// Link the protocol adapter and generated app into the same host so that
// there is exactly one deox_async thread-local task registry.
use deox_network as _;
use std::{env, sync::OnceLock, time::Duration};

#[allow(dead_code)]
mod dx {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

static ROOT: OnceLock<Vec<u8>> = OnceLock::new();

#[unsafe(no_mangle)]
unsafe extern "C" fn demo_root(dst: *mut u8, n: usize) -> usize {
    let Some(data) = ROOT.get() else { return 0 };
    if data.len() > n {
        return 0;
    }
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), dst, data.len()) };
    data.len()
}

fn main() {
    let port = env::args().nth(1).unwrap().parse().unwrap();
    let mode = env::args().nth(2).unwrap().parse().unwrap();
    if let Some(path) = env::args().nth(3) {
        ROOT.set(std::fs::read(path).unwrap()).unwrap();
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, async {
        // The test server withholds the rest of the body. The same thread
        // must still run our timer and drop the suspended Deox task.
        if mode == 6 {
            let task = tokio::task::spawn_local(unsafe { dx::fetch(port, mode) });
            tokio::time::sleep(Duration::from_millis(400)).await;
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            tokio::task::yield_now().await;
            println!("cancelled");
        } else if mode == 10 {
            let first = tokio::task::spawn_local(unsafe { dx::fetch(port, mode) });
            let second = tokio::task::spawn_local(unsafe { dx::fetch(port, mode) });
            println!("{}", first.await.unwrap() + second.await.unwrap());
        } else {
            let value =
                tokio::time::timeout(Duration::from_secs(5), unsafe { dx::fetch(port, mode) })
                    .await
                    .unwrap();
            println!("{value}");
        }
        if matches!(mode, 6 | 11) {
            // Remain live until the server has observed EOF.
            tokio::task::spawn_blocking(|| std::io::stdin().read_line(&mut String::new()))
                .await
                .unwrap()
                .unwrap();
        }
    });
}
