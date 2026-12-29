use std::cell::RefCell;

use agent_proto::rpc::{DbInsightsView, DbMetricsStatus};
use host_runner::db_metrics::Database;
use host_runner::db_metrics::insights::{TopError, insights, postgres_top};
use host_runner::db_studio::{DbEngine, DbTarget, StudioError, StudioQueryResult};
use serde_json::{Value, json};

fn result(columns: &[&str], row: Vec<Value>) -> StudioQueryResult {
    StudioQueryResult {
        columns: columns.iter().map(|column| column.to_string()).collect(),
        rows: vec![row],
        engine: DbEngine::Postgres,
        row_count: 1,
        truncated: false,
        affected_rows: None,
        elapsed_ms: 0,
        notice: None,
    }
}

/// A server in the given state, and every statement it was sent. Like Postgres, it errors when the
/// view is read while it cannot be.
async fn ask_server(installed: bool, preloaded: bool, timed: bool) -> (Result<usize, TopError>, Vec<String>) {
    let asked = RefCell::new(Vec::new());
    let outcome = postgres_top(|query| {
        asked.borrow_mut().push(query.to_string());
        let reply = if query.contains("FROM pg_extension") {
            Ok(result(
                &["installed", "preloaded", "timed"],
                vec![json!(installed), json!(preloaded), json!(timed)],
            ))
        } else if installed && preloaded && timed {
            Ok(result(&["id", "query"], vec![json!("1"), json!("SELECT 1")]))
        } else {
            Err(StudioError::invalid("relation \"pg_stat_statements\" does not exist"))
        };
        std::future::ready(reply)
    })
    .await;
    (outcome.map(|entries| entries.len()), asked.into_inner())
}

fn reads_the_view(query: &str) -> bool {
    query.contains("FROM pg_stat_statements")
}

#[tokio::test]
async fn the_view_is_never_read_without_the_extension_or_its_library() {
    for (installed, preloaded) in [(false, false), (false, true), (true, false)] {
        let (outcome, asked) = ask_server(installed, preloaded, installed).await;
        assert!(matches!(outcome, Err(TopError::NotEnabled)), "{outcome:?}");
        assert_eq!(asked.len(), 1);
        assert!(!reads_the_view(&asked[0]));
    }
}

#[tokio::test]
async fn an_extension_without_execution_times_is_not_read() {
    let (outcome, asked) = ask_server(true, true, false).await;
    assert!(matches!(outcome, Err(TopError::Outdated)), "{outcome:?}");
    assert!(!asked.iter().any(|query| reads_the_view(query)));
}

#[tokio::test]
async fn a_ready_server_is_read_after_the_check() {
    let (outcome, asked) = ask_server(true, true, true).await;
    assert_eq!(outcome.unwrap(), 1);
    assert_eq!(asked.len(), 2);
    assert!(reads_the_view(&asked[1]));
}

/// `STUDIO_POSTGRES=host:port:password STUDIO_TOP=NOT_ENABLED cargo test -p host_runner --test
/// db_insights -- --ignored`, then read the server's log: it must hold no `ERROR:` line.
#[tokio::test]
#[ignore = "needs a Postgres server"]
async fn a_real_server_answers_with_the_expected_status() {
    let address = std::env::var("STUDIO_POSTGRES").expect("STUDIO_POSTGRES");
    let mut parts = address.splitn(3, ':');
    let database = Database {
        name: "live".into(),
        target: DbTarget {
            engine: DbEngine::Postgres,
            host: parts.next().unwrap().into(),
            port: parts.next().unwrap().parse().unwrap(),
            password: parts.next().map(Into::into),
            user: None,
            database: None,
        },
        reachable: true,
    };
    let answer = insights(&database, DbInsightsView::Top).await;
    let name = std::env::var("STUDIO_TOP").expect("STUDIO_TOP").to_lowercase();
    let expected: DbMetricsStatus = serde_json::from_value(json!(name)).unwrap();
    assert_ne!(
        expected,
        DbMetricsStatus::Unspecified,
        "a status name such as OK or NOT_ENABLED"
    );
    assert_eq!(answer.status, expected, "{}", answer.notice);
}
