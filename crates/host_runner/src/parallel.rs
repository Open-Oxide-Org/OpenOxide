//! Short blocking work shared by a few scoped threads.

/// Runs `work` on up to `workers` threads and returns what each produced. A thread the OS refuses
/// is simply missing; the calling thread always does a share, so the work gets done.
pub(crate) fn run<T: Send>(workers: usize, work: impl Fn() -> T + Sync) -> Vec<T> {
    std::thread::scope(|scope| {
        let spawned: Vec<_> = (1..workers)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, &work).ok())
            .collect();
        let mut results = vec![work()];
        results.extend(spawned.into_iter().filter_map(|worker| worker.join().ok()));
        results
    })
}
