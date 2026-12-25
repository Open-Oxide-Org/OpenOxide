//! The drivers against real servers. Each test runs when its `STUDIO_*` variable holds
//! `host:port:password`, e.g. `STUDIO_POSTGRES=127.0.0.1:5432:secret cargo test -p host_runner
//! --test db_studio_live -- --ignored`.

use host_runner::db_studio::{
    DbEngine, DbTarget, SchemaRequest, StudioError, StudioQueryRequest, StudioQueryResult, query, schema,
};
use serde_json::json;

fn target(variable: &str, engine: DbEngine, user: Option<&str>, database: Option<&str>) -> Option<DbTarget> {
    let value = std::env::var(variable).ok()?;
    let mut parts = value.splitn(3, ':');
    Some(DbTarget {
        engine,
        host: parts.next()?.into(),
        port: parts.next()?.parse().ok()?,
        password: parts.next().filter(|password| !password.is_empty()).map(Into::into),
        user: user.map(Into::into),
        database: database.map(Into::into),
    })
}

async fn run(target: &DbTarget, text: &str, read_only: bool) -> Result<StudioQueryResult, StudioError> {
    let request = StudioQueryRequest {
        query: text.into(),
        read_only,
        limit: Some(2),
        timeout_secs: Some(10),
    };
    query(target, &request).await
}

async fn names(target: &DbTarget, pattern: &str) -> Vec<String> {
    let request = SchemaRequest {
        pattern: Some(pattern.into()),
        ..Default::default()
    };
    let page = schema(target, &request).await.unwrap();
    page.items.into_iter().map(|item| item.name).collect()
}

async fn exercise_sql(target: DbTarget) {
    run(&target, "DROP TABLE IF EXISTS studio_t", false).await.unwrap();
    run(&target, "CREATE TABLE studio_t (id INT, label TEXT)", false)
        .await
        .unwrap();
    let inserted = run(
        &target,
        "INSERT INTO studio_t VALUES (1, 'a'), (2, NULL), (3, 'c')",
        false,
    )
    .await
    .unwrap();
    assert_eq!(inserted.affected_rows, Some(3));

    let found = run(&target, "SELECT id, label FROM studio_t ORDER BY id", true)
        .await
        .unwrap();
    assert_eq!(found.columns, ["id", "label"]);
    assert_eq!(found.rows, [[json!(1), json!("a")], [json!(2), json!(null)]]);
    assert!(found.truncated);
    assert_eq!(names(&target, "studio_").await, ["studio_t"]);
    assert!(matches!(
        run(&target, "SELECT nope FROM studio_t", true).await,
        Err(StudioError::Invalid(_))
    ));

    let script = run(
        &target,
        "INSERT INTO studio_t VALUES (4, 'd;'); UPDATE studio_t SET label = 'e' WHERE id > 2;\n\
         SELECT id FROM studio_t ORDER BY id; DELETE FROM studio_t WHERE id = 4; -- done",
        false,
    )
    .await
    .unwrap();
    assert_eq!(script.columns, ["id"]);
    assert_eq!(script.rows, [[json!(1)], [json!(2)]]);
    assert!(script.truncated);
    assert_eq!(script.affected_rows, Some(4));
    assert_eq!(
        script.notice.as_deref(),
        Some("Executed 4 statements (showing result from statement 3).")
    );

    let read = run(&target, "SELECT 1; SELECT count(*) FROM studio_t;", true)
        .await
        .unwrap();
    assert_eq!(read.rows, [[json!(3)]]);

    let failed = run(
        &target,
        "DELETE FROM studio_t WHERE id = 1; SELECT nope FROM studio_t; DELETE FROM studio_t",
        false,
    )
    .await
    .unwrap_err();
    assert!(failed.message().starts_with("Statement 2 of 3 failed: "), "{failed}");
    let kept = run(&target, "SELECT count(*) FROM studio_t", true).await.unwrap();
    assert_eq!(kept.rows, [[json!(2)]]);
    run(&target, "DROP TABLE studio_t", false).await.unwrap();
}

#[tokio::test]
#[ignore = "needs a PostgreSQL server"]
async fn postgres() {
    let Some(target) = target(
        "STUDIO_POSTGRES",
        DbEngine::Postgres,
        Some("postgres"),
        Some("postgres"),
    ) else {
        return;
    };
    // The server refuses a write the word guard cannot see.
    run(&target, "CREATE SEQUENCE IF NOT EXISTS studio_s", false)
        .await
        .unwrap();
    assert!(matches!(
        run(&target, "SELECT nextval('studio_s')", true).await,
        Err(StudioError::ReadOnly(_))
    ));
    let typed = run(
        &target,
        "SELECT true, 1.5::float8, '{\"a\":1}'::jsonb, 12.50::numeric",
        true,
    )
    .await
    .unwrap();
    assert_eq!(
        typed.rows[0],
        [json!(true), json!(1.5), json!({"a": 1}), json!("12.50")]
    );
    let exact = run(&target, "SELECT '{\"id\": 9007199254740993}'::jsonb", true)
        .await
        .unwrap();
    assert_eq!(exact.rows, [[json!("{\"id\": 9007199254740993}")]]);
    exercise_sql(target).await;
}

#[tokio::test]
#[ignore = "needs a MySQL server"]
async fn mysql() {
    let Some(target) = target("STUDIO_MYSQL", DbEngine::MySql, Some("root"), Some("app")) else {
        return;
    };
    let typed = run(
        &target,
        "SELECT CAST(0.1 AS FLOAT), CAST('01:02:03.000500' AS TIME(6))",
        true,
    )
    .await
    .unwrap();
    assert_eq!(typed.rows, [[json!(0.1), json!("01:02:03.000500")]]);
    exercise_sql(target).await;
}

#[tokio::test]
#[ignore = "needs a MariaDB server"]
async fn mariadb() {
    let Some(target) = target("STUDIO_MARIADB", DbEngine::MariaDb, Some("root"), Some("app")) else {
        return;
    };
    exercise_sql(target).await;
}

#[tokio::test]
#[ignore = "needs a libSQL server"]
async fn libsql() {
    let Some(target) = target("STUDIO_LIBSQL", DbEngine::LibSql, Some("admin"), None) else {
        return;
    };
    run(
        &target,
        "DROP TABLE IF EXISTS studio_g; CREATE TABLE studio_g (n INT);\n\
         CREATE TRIGGER studio_tr AFTER INSERT ON studio_g BEGIN\n\
         UPDATE studio_g SET n = n + 1; SELECT 1; END;\n\
         INSERT INTO studio_g VALUES (1)",
        false,
    )
    .await
    .unwrap();
    let fired = run(&target, "SELECT n FROM studio_g", true).await.unwrap();
    assert_eq!(fired.rows, [[json!(2)]]);
    run(&target, "DROP TABLE studio_g", false).await.unwrap();
    exercise_sql(target).await;
}

#[tokio::test]
#[ignore = "needs a MongoDB server"]
async fn mongodb() {
    let Some(target) = target("STUDIO_MONGODB", DbEngine::MongoDb, Some("root"), Some("app")) else {
        return;
    };
    let _ = run(&target, r#"{"drop": "studio_c"}"#, false).await;
    let inserted = run(
        &target,
        r#"{"insert": "studio_c", "documents": [{"n": 1}, {"n": 2}, {"n": 3}]}"#,
        false,
    )
    .await
    .unwrap();
    assert_eq!(inserted.affected_rows, Some(3));

    let found = run(&target, r#"{"find": "studio_c", "sort": {"n": 1}}"#, true)
        .await
        .unwrap();
    assert_eq!(found.columns, ["_id", "n"]);
    assert_eq!(found.row_count, 2);
    assert!(found.truncated);
    let grouped = run(
        &target,
        r#"{"aggregate": "studio_c", "pipeline": [{"$count": "all"}]}"#,
        true,
    )
    .await
    .unwrap();
    assert_eq!(grouped.rows, [[json!(3)]]);
    assert_eq!(names(&target, "studio").await, ["studio_c"]);
}

#[tokio::test]
#[ignore = "needs a Redis server"]
async fn redis() {
    let Some(target) = target("STUDIO_REDIS", DbEngine::Redis, None, None) else {
        return;
    };
    run(&target, "DEL studio:h", false).await.unwrap();
    run(&target, "HSET studio:h a 1 b 2", false).await.unwrap();
    let hash = run(&target, "HGETALL studio:h", true).await.unwrap();
    assert_eq!(hash.columns, ["field", "value"]);
    assert_eq!(hash.rows, [[json!("a"), json!("1")], [json!("b"), json!("2")]]);
    assert_eq!(names(&target, "studio:").await, ["studio:h"]);
    run(&target, "DEL studio:h", false).await.unwrap();

    let several = run(&target, "SET #studio one\nGET #studio\n", false).await.unwrap();
    assert_eq!(several.columns, ["command", "result"]);
    assert_eq!(
        several.rows,
        [
            [json!("SET #studio one"), json!("OK")],
            [json!("GET #studio"), json!("one")]
        ]
    );
    run(&target, "DEL #studio", false).await.unwrap();
    // Blocks for longer than the client's own half-second default.
    let waited = run(&target, "BLPOP studio:none 1", false).await.unwrap();
    assert_eq!(waited.rows, [[json!(null)]]);
}
