use std::process::ExitCode;

// mimalloc handles a server's many small, short-lived allocations across threads faster than the system allocator...
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const MAX_DEFAULT_WORKERS: usize = 4;
/// A deployment's future overflows Tokio's 2 MiB default in a debug build, which aborts the whole worker.
const THREAD_STACK_BYTES: &str = "16777216";

fn main() -> ExitCode {
    // The framework builds the Tokio runtime itself, and Tokio reads this variable when it does.
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        // SAFETY: no other thread has started yet; the framework spawns its runtime inside `run`.
        unsafe { std::env::set_var("TOKIO_WORKER_THREADS", cores.min(MAX_DEFAULT_WORKERS).to_string()) };
    }

    if std::env::var_os("RUST_MIN_STACK").is_none() {
        // SAFETY: as above, no other thread has started yet.
        unsafe { std::env::set_var("RUST_MIN_STACK", THREAD_STACK_BYTES) };
    }

    // Spans reach the dev inspector in half a second instead of the SDK's five.
    #[cfg(feature = "devtools")]
    if std::env::var_os("OTEL_BSP_SCHEDULE_DELAY").is_none() {
        // SAFETY: as above, no other thread has started yet.
        unsafe { std::env::set_var("OTEL_BSP_SCHEDULE_DELAY", "500") };
    }

    app::configure().run()
}
