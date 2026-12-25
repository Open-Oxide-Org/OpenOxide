//! Regressions for the database studio's data-safety bugs, none of which need a database.

use std::time::Duration;

use host_runner::db_studio::mongo::bound_time;
use host_runner::db_studio::sql::{Dialect, check, mysql_value, split};
use host_runner::db_studio::{StudioError, json_text, redis};
use mongodb::bson::doc;
use mysql_async::Column;
use mysql_async::consts::ColumnType;
use serde_json::json;

fn words(text: &str) -> Vec<Vec<String>> {
    redis::parse(text, false)
        .unwrap()
        .into_iter()
        .map(|command| {
            command
                .words
                .iter()
                .map(|word| String::from_utf8_lossy(word).into_owned())
                .collect()
        })
        .collect()
}

#[test]
fn every_redis_line_is_its_own_command() {
    assert_eq!(words("DEL a\nGET b\r\n\n  \n"), [vec!["DEL", "a"], vec!["GET", "b"]]);
    assert_eq!(redis::parse(" DEL a \nGET b", false).unwrap()[0].text, "DEL a");
    assert!(matches!(
        redis::parse("GET a\nDEL a", true),
        Err(StudioError::ReadOnly(_))
    ));
}

#[test]
fn redis_words_are_read_as_redis_cli_reads_them() {
    assert_eq!(words("EXISTS #foo a#b # c"), [["EXISTS", "#foo", "a#b", "#", "c"]]);
    assert_eq!(
        words(r#"SET "a \"b\"\n\x41" 'c\'d \n' """#),
        [["SET", "a \"b\"\nA", "c'd \\n", ""]]
    );
    assert_eq!(words(r"GET a\b"), [["GET", r"a\b"]]);
    assert_eq!(words("SET k \"two\nlines\""), [["SET", "k", "two\nlines"]]);
    for text in ["GET \"a", "GET 'a'b", "  \n "] {
        assert!(
            matches!(redis::parse(text, false), Err(StudioError::Invalid(_))),
            "{text}"
        );
    }
}

#[test]
fn json_that_a_browser_would_round_stays_exact_text() {
    for raw in [
        r#"{"id": 9007199254740993}"#,
        "[-9223372036854775807]",
        r#"{"price": 0.1000000000000000000001}"#,
        "1e400",
    ] {
        assert_eq!(json_text(raw), json!(raw));
    }
    assert_eq!(
        json_text(r#"{"id": 9007199254740991, "ratio": 0.1, "big": 1e20, "text": "\"9007199254740993"}"#),
        json!({ "id": 9_007_199_254_740_991_i64, "ratio": 0.1, "big": 1e20, "text": "\"9007199254740993" })
    );
    assert_eq!(json_text("1.50"), json!(1.5));
}

#[test]
fn aliases_and_qualified_columns_are_not_writes() {
    for sql in ["SELECT 1 AS call", "SELECT t.lock, \"t\".do FROM t", "SELECT 2 as set"] {
        assert_eq!(check(sql, Dialect::Postgres, true), Ok(()), "{sql}");
    }
    for sql in ["CALL p()", "SELECT 1. INTO copy", "WITH x AS (DELETE FROM t) SELECT 1"] {
        assert!(check(sql, Dialect::Postgres, true).is_err(), "{sql}");
    }
}

#[test]
fn postgres_functions_that_outlive_a_read_only_transaction_are_refused() {
    for function in [
        "pg_stat_reset",
        "pg_stat_statements_reset",
        "pg_switch_wal",
        "pg_drop_replication_slot",
        "pg_create_logical_replication_slot",
        "pg_wal_replay_pause",
    ] {
        let sql = format!("SELECT {function}()");
        assert!(
            matches!(check(&sql, Dialect::Postgres, true), Err(StudioError::ReadOnly(_))),
            "{sql}"
        );
    }
}

#[test]
fn a_run_that_would_leave_a_transaction_open_is_refused() {
    for (sql, dialect) in [
        ("BEGIN; UPDATE t SET a = 1", Dialect::Postgres),
        ("begin", Dialect::Postgres),
        ("START TRANSACTION; DELETE FROM t", Dialect::MySql),
        ("SET autocommit = 0; DELETE FROM t", Dialect::MySql),
        ("BEGIN; SAVEPOINT a; ROLLBACK TO a", Dialect::Postgres),
        ("COMMIT; BEGIN; DELETE FROM t", Dialect::Sqlite),
        ("SAVEPOINT a; DELETE FROM t", Dialect::Sqlite),
    ] {
        assert!(
            matches!(check(sql, dialect, false), Err(StudioError::Invalid(_))),
            "{sql}"
        );
    }
    for (sql, dialect) in [
        ("BEGIN; UPDATE t SET a = 1; COMMIT", Dialect::Postgres),
        ("BEGIN; DELETE FROM t; ROLLBACK;", Dialect::Sqlite),
        ("START TRANSACTION; CREATE TABLE x (a INT)", Dialect::MySql),
        ("SAVEPOINT a; DELETE FROM t; RELEASE a", Dialect::Sqlite),
        ("SELECT CASE WHEN a THEN 'begin' END FROM t", Dialect::Postgres),
    ] {
        assert_eq!(check(sql, dialect, false), Ok(()), "{sql}");
    }
}

#[test]
fn a_libsql_trigger_body_is_one_statement() {
    let trigger = "CREATE TEMP TRIGGER a AFTER INSERT ON t BEGIN\n  \
                   UPDATE t SET n = CASE WHEN 1 THEN 2 END;\n  DELETE FROM log;\nEND";
    let script = format!("{trigger};\nSELECT 1; CREATE TABLE u (a INT);");
    assert_eq!(
        split(&script, Dialect::Sqlite, false),
        Ok(vec![trigger, "SELECT 1", "CREATE TABLE u (a INT)"])
    );
}

#[test]
fn mongo_writes_carry_a_server_side_time_limit() {
    let limit = Duration::from_secs(10);
    for (asked, expected) in [(None, 10_000_i64), (Some(0), 10_000), (Some(60_000), 10_000)] {
        let mut command = doc! { "delete": "users" };
        if let Some(ms) = asked {
            command.insert("maxTimeMS", ms as i64);
        }
        bound_time(&mut command, limit);
        assert_eq!(command.get_i64("maxTimeMS"), Ok(expected));
        assert_eq!(command.keys().next().map(String::as_str), Some("delete"));
    }
    let mut command = doc! { "delete": "users", "maxTimeMS": 5 };
    bound_time(&mut command, limit);
    assert_eq!(command.get_i32("maxTimeMS"), Ok(5));
}

#[test]
fn mysql_floats_and_times_print_as_stored() {
    let value = |value, kind| mysql_value(value, &Column::new(kind));
    assert_eq!(
        value(mysql_async::Value::Float(0.1), ColumnType::MYSQL_TYPE_FLOAT),
        json!(0.1)
    );
    assert_eq!(
        value(
            mysql_async::Value::Time(true, 1, 2, 3, 4, 500),
            ColumnType::MYSQL_TYPE_TIME
        ),
        json!("-26:03:04.000500")
    );
    assert_eq!(
        value(
            mysql_async::Value::Time(false, 0, 2, 3, 4, 0),
            ColumnType::MYSQL_TYPE_TIME
        ),
        json!("02:03:04")
    );
}
