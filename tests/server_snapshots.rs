//! Cached looks at a server: served again without asking, read live on demand, dropped on change.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use app::services::server::inspection::Inspected;
use app::services::server::snapshot::{self, Kind, Snapshot};
use laravel::testing::prelude::*;

#[derive(Clone, Default)]
struct Host(Arc<AtomicUsize>);

impl Host {
    async fn look(&self, server_id: u64, refresh: bool, up: bool) -> laravel::Result<Snapshot<usize>> {
        let asked = self.0.clone();
        snapshot::read(server_id, Kind::Updates, refresh, move || {
            let asked = asked.clone();
            async move {
                let report = asked.fetch_add(1, Ordering::SeqCst) + 1;
                match up {
                    true => Inspected::Ready { report },
                    false => Inspected::Unavailable {
                        reason: report.to_string(),
                    },
                }
            }
        })
        .await
    }

    fn asked(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

#[laravel::test]
async fn a_cached_look_is_reused_until_refreshed_or_the_server_changes(_app: Application) -> laravel::Result<()> {
    let host = Host::default();

    let first = host.look(1, false, true).await?;
    let again = host.look(1, false, true).await?;
    assert_eq!(again.inspected, Inspected::Ready { report: 1 });
    assert_eq!(again.measured_at, first.measured_at);
    assert!(!again.stale);

    assert_eq!(
        host.look(1, true, true).await?.inspected,
        Inspected::Ready { report: 2 }
    );
    assert_eq!(
        host.look(1, false, true).await?.inspected,
        Inspected::Ready { report: 2 }
    );

    snapshot::invalidate(1).await?;
    assert_eq!(
        host.look(1, false, true).await?.inspected,
        Inspected::Ready { report: 3 }
    );

    snapshot::invalidate(2).await?;
    host.look(1, false, true).await?;
    assert_eq!(host.asked(), 3);

    Ok(())
}

#[laravel::test]
async fn an_old_look_is_served_as_stale_and_an_old_failure_is_read_again(app: Application) -> laravel::Result<()> {
    let working = Host::default();
    let failing = Host::default();
    working.look(1, false, true).await?;
    failing.look(2, false, false).await?;

    app.travel(31.seconds());

    let old = working.look(1, false, true).await?;
    assert_eq!(old.inspected, Inspected::Ready { report: 1 });
    assert!(old.stale);
    assert_eq!(
        failing.look(2, false, false).await?.inspected,
        Inspected::Unavailable { reason: "2".into() }
    );

    Ok(())
}
