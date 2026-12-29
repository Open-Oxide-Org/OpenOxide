use app::services::log_files::{self, ChunkAt, LogKind, OLDER_BYTES, TAIL_BYTES};
use laravel::testing::prelude::*;

fn numbered(lines: usize) -> String {
    (0..lines).map(|n| format!("line {n:06} é\n")).collect()
}

#[laravel::test]
async fn older_chunks_rebuild_the_log_from_its_tail(_app: Application) -> laravel::Result<()> {
    let path = LogKind::Deployment.path(900_001);
    let text = numbered(12_000);
    log_files::write(&path, &text).await?;

    let tail = log_files::chunk(Some(&path), ChunkAt::Tail).await;
    assert!(tail.text.len() as u64 <= TAIL_BYTES);
    assert!(tail.text.starts_with("line "), "starts on a line");
    assert_eq!(tail.offset, text.len() as u64);

    let (mut start, mut rebuilt) = (tail.start, tail.text);
    while start > 0 {
        let older = log_files::chunk(
            Some(&path),
            ChunkAt::Before {
                before: start,
                after: 0,
            },
        )
        .await;
        assert!(older.text.len() as u64 <= OLDER_BYTES);
        assert!(older.text.starts_with("line "));
        assert_eq!(older.offset, start);
        rebuilt = older.text + &rebuilt;
        start = older.start;
    }
    assert_eq!(rebuilt, text);

    log_files::delete(Some(&path)).await;
    Ok(())
}

#[laravel::test]
async fn following_returns_only_what_was_appended(_app: Application) -> laravel::Result<()> {
    let path = LogKind::Deployment.path(900_002);
    log_files::write(&path, "one\n").await?;
    let first = log_files::chunk(Some(&path), ChunkAt::Tail).await;
    log_files::append(&path, "two\n").await?;

    let next = log_files::chunk(Some(&path), ChunkAt::From(first.offset)).await;
    assert_eq!((next.text.as_str(), next.start, next.offset), ("two\n", 4, 8));

    // A rewritten, shorter file is reported by where it now ends.
    log_files::write(&path, "new\n").await?;
    let rewritten = log_files::chunk(Some(&path), ChunkAt::From(next.offset)).await;
    assert_eq!((rewritten.text.as_str(), rewritten.offset), ("", 4));

    log_files::delete(Some(&path)).await;
    Ok(())
}

#[laravel::test]
async fn a_line_longer_than_a_chunk_is_split_on_a_character(_app: Application) -> laravel::Result<()> {
    let path = LogKind::Deployment.path(900_003);
    let text = "é".repeat(TAIL_BYTES as usize);
    log_files::write(&path, &format!("{text}x")).await?;

    let tail = log_files::chunk(Some(&path), ChunkAt::Tail).await;
    assert!(!tail.text.contains('\u{FFFD}'));
    assert!(tail.text.ends_with("éx"));

    log_files::delete(Some(&path)).await;
    Ok(())
}

#[laravel::test]
async fn embedding_sends_the_tail_and_says_where_it_starts(_app: Application) -> laravel::Result<()> {
    let path = LogKind::Deployment.path(900_004);
    log_files::write(&path, &numbered(5_000)).await?;

    let value = log_files::embed(&serde_json::json!({}), "logs", Some(&path)).await;
    assert!(value["logs"].as_str().unwrap().len() as u64 <= TAIL_BYTES);
    assert!(value["logs_start"].as_u64().unwrap() > 0);

    log_files::write(&path, "short\n").await?;
    let value = log_files::embed(&serde_json::json!({}), "logs", Some(&path)).await;
    assert_eq!(value["logs"], "short\n");
    assert!(value.get("logs_start").is_none());

    log_files::delete(Some(&path)).await;
    Ok(())
}
