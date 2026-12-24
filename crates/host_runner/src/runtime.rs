//! The daemon's Tokio runtime, sized for a 1 vCPU / 1 GB VPS.

use std::time::Duration;

/// Only short, deadline-bound work may use the blocking pool (Docker reads, SQLite, DNS, files);
/// anything that lasts as long as a caller wants gets a thread of its own, or it would queue the rest.
const BLOCKING_THREADS: usize = 8;
/// A burst's threads and stacks are returned soon after it.
const BLOCKING_KEEP_ALIVE: Duration = Duration::from_secs(2);

pub fn build() -> std::io::Result<tokio::runtime::Runtime> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        // One more than the work may use, for the thread that stays.
        .max_blocking_threads(BLOCKING_THREADS + 1)
        .thread_keep_alive(BLOCKING_KEEP_ALIVE)
        .build()?;
    keep_one_blocking_thread(&runtime);
    Ok(runtime)
}

/// Tokio panics, which here aborts the daemon, when the OS refuses a thread to an empty blocking
/// pool; with one thread always in it, the work waits instead.
fn keep_one_blocking_thread(runtime: &tokio::runtime::Runtime) {
    let (alive, gone) = std::sync::mpsc::channel::<()>();
    // Dropped with the runtime's tasks, which releases the thread before the pool is joined.
    runtime.spawn(async move {
        let _alive = alive;
        std::future::pending::<()>().await
    });
    runtime.spawn_blocking(move || {
        let _ = gone.recv();
    });
}
