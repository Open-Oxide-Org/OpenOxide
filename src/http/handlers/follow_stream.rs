//! The event stream behind a followed log on a host. Only the news that there is more is sent;
//! the page reads the lines from the log's own endpoint, so both show the same thing.

use std::time::Duration;

use laravel::http::sse::{Event, EventStream};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::services::server::executor::{Route, ServerExecutor};

/// How long one follow lasts on the host before the browser reconnects.
pub(crate) const FOLLOW: Duration = Duration::from_secs(900);

/// Runs `follow` on the host and sends `grown` when it has printed, at most once every `gap`, and
/// `ended` when it stops early. Leaving the page stops the command on the host.
pub(crate) fn follow_stream<T, F, Fut>(server: ServerExecutor, gap: Duration, follow: F) -> EventStream
where
    T: Send + 'static,
    F: FnOnce(ServerExecutor, mpsc::Sender<T>) -> Fut + Send + 'static,
    Fut: Future<Output = ()> + Send + 'static,
{
    EventStream::channel(async move |sender| {
        // Without the host's link a follow would be queued and its output kept in the database.
        if server.route() == Route::Agent && server.agent_client().await.is_none() {
            sender.send(Event::new("ended", "")).await?;
            return Ok(());
        }
        let started = Instant::now();
        let (output, mut written) = mpsc::channel(64);
        let announce = async {
            while written.recv().await.is_some() {
                tokio::time::sleep(gap).await;
                for _ in 0..written.len() {
                    let _ = written.try_recv();
                }
                sender.send(Event::new("grown", "")).await?;
            }
            laravel::Result::<()>::Ok(())
        };
        let following = tokio::time::timeout(FOLLOW, follow(server, output));
        let (_, announced) = tokio::join!(following, announce);
        announced?;
        if started.elapsed() < FOLLOW {
            sender.send(Event::new("ended", "")).await?;
        }
        Ok(())
    })
}
