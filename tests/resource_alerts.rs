use app::events::ServerMetricsUpdated;
use app::jobs::SendResourceAlert;
use app::services::notifications::resources::{Resource, Transition, Watch};
use laravel::queue;
use laravel::testing::prelude::*;

const DISK: Resource = Resource::Disk;
const MEMORY: Resource = Resource::Memory;

fn run(resource: Resource, readings: &[(f64, i64)]) -> Vec<Option<Transition>> {
    let mut watch = Watch::default();
    readings
        .iter()
        .map(|&(percent, at)| {
            let (next, transition) = watch.advance(resource.threshold(), percent, at);
            watch = next;
            transition
        })
        .collect()
}

#[test]
fn a_full_disk_is_reported_once_and_cleared_only_well_below_the_limit() {
    let seen = run(
        DISK,
        &[
            (90.0, 0),
            (91.0, 1),
            (89.0, 2),
            (92.0, 3),
            (85.0, 4),
            (84.0, 5),
            (84.0, 6),
        ],
    );

    assert_eq!(
        seen,
        [
            None,
            Some(Transition::Raised),
            None,
            None,
            None,
            Some(Transition::Cleared),
            None
        ]
    );
}

#[test]
fn memory_must_stay_high_for_five_minutes() {
    let steady = run(MEMORY, &[(96.0, 0), (97.0, 150), (96.0, 300)]);
    assert_eq!(steady, [None, None, Some(Transition::Raised)]);

    let dipped = run(MEMORY, &[(96.0, 0), (50.0, 150), (96.0, 300)]);
    assert_eq!(dipped, [None, None, None]);
}

#[test]
fn a_silence_does_not_count_as_high_memory() {
    let seen = run(MEMORY, &[(96.0, 0), (96.0, 3600), (96.0, 3900)]);

    assert_eq!(seen, [None, None, Some(Transition::Raised)]);
}

async fn sample(disk_used: u64, disk_total: u64) -> laravel::Result<()> {
    ServerMetricsUpdated {
        server_id: 7,
        cpu_percent: 0.0,
        mem_used: 1,
        mem_total: 100,
        disk_used,
        disk_total,
        load1: 0.0,
        containers_running: 0,
        net_rx: 0,
        net_tx: 0,
        recorded_at: laravel::now().to_string(),
    }
    .dispatch()
    .await?;
    Ok(())
}

#[laravel::test]
async fn samples_queue_one_alert_per_change(_app: Application) -> laravel::Result<()> {
    let queue = queue::fake();

    sample(95, 100).await?;
    sample(96, 100).await?;
    // An unread disk says nothing, so the alert stays open.
    sample(0, 0).await?;
    queue.assert_pushed_where::<SendResourceAlert>(|job| {
        job.server_id == 7 && job.resource == DISK && job.transition == Transition::Raised
    });
    queue.assert_pushed_times::<SendResourceAlert>(1);

    sample(10, 100).await?;
    queue.assert_pushed_times::<SendResourceAlert>(2);

    Ok(())
}
