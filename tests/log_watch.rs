//! A log stream wakes when its file changes, not on a timer.

use std::time::Duration;

use laravel::testing::prelude::*;

use app::services::log_files;
use app::services::log_watch::{changes, touch};

#[laravel::test]
async fn an_append_and_a_touch_wake_the_stream(_app: Application) -> laravel::Result<()> {
    let path = "package-runs/watched.log";
    let mut changed = changes(path).await;
    let soon = Duration::from_secs(2);

    log_files::append(path, "first\n").await?;
    assert!(tokio::time::timeout(soon, changed.wait()).await.is_ok());

    let mut changed = changes(path).await;
    touch(path).await;
    assert!(tokio::time::timeout(soon, changed.wait()).await.is_ok());
    log_files::delete_all(vec![path.to_string()]).await;
    Ok(())
}
