//! The one place gpui meets Tokio: reqwest needs a Tokio runtime, gpui has its own executors.
//!
//! A single runtime with one worker thread runs all network work. [`spawn`] hands back a plain
//! future, so gpui tasks can await it like anything else.

#[cfg(not(target_family = "wasm"))]
pub use native::spawn;

/// In the browser reqwest runs on the page's own `fetch`, so network futures need no runtime:
/// they run as they are on gpui's executor.
#[cfg(target_family = "wasm")]
pub fn spawn<F: Future + 'static>(future: F) -> F {
    future
}

#[cfg(not(target_family = "wasm"))]
mod native {
    use std::sync::LazyLock;

    static RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("arxiv-net")
            .enable_all()
            .build()
            // Only fails if the OS refuses to start a thread; nothing works without it.
            .expect("failed to start the network runtime")
    });

    /// Runs `future` on the Tokio runtime; await the result from any executor.
    pub fn spawn<F>(future: F) -> impl Future<Output = F::Output> + Send + 'static
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let handle = RUNTIME.spawn(future);
        async move {
            // Tasks are never aborted, so the only error is a panic; re-raise it here.
            handle
                .await
                .unwrap_or_else(|e| std::panic::resume_unwind(e.into_panic()))
        }
    }
}

/// Minimal executor for tests: polls on the current thread, parking between wake-ups.
#[cfg(all(test, not(target_family = "wasm")))]
pub fn block_on<F: Future>(future: F) -> F::Output {
    use std::{
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake},
        thread::{self, Thread},
    };
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Arc::new(Unpark(thread::current())).into();
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_reaches_a_non_tokio_executor() {
        // tokio::time::sleep panics outside a Tokio runtime, so this proves where it ran.
        let value = block_on(spawn(async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            42
        }));
        assert_eq!(value, 42);
    }
}
