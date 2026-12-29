//! The database studio's read-only guards, caps and result shaping, none of which need a database.

use host_runner::db_studio::mongo::{self, json, table};
use host_runner::db_studio::script::Script;
use host_runner::db_studio::sql::{Dialect, MAX_STATEMENTS, check, split};
use host_runner::db_studio::{
    DbEngine, DbTarget, Limits, MAX_RESULT_BYTES, Output, Rows, StudioError, StudioQueryRequest, query, redis, wire,
};
use mongodb::bson::{Bson, doc, oid::ObjectId};
use serde_json::{Value, json};

fn refused(result: Result<(), StudioError>) -> bool {
    matches!(result, Err(StudioError::ReadOnly(_)))
}

#[test]
fn reading_statements_pass_the_read_only_guard() {
    for sql in [
        "SELECT * FROM users LIMIT 50",
        "  -- newest first\n select 1;  ",
        "WITH recent AS (SELECT 1) SELECT * FROM recent",
        "EXPLAIN ANALYZE SELECT 1",
        "SELECT 'DROP TABLE users; --', \"delete\" FROM t",
        "SELECT $tag$ ; delete $tag$",
        "SELECT e'it\\'s; drop'",
        "SELECT /* outer /* nested ; */ still comment */ 1",
    ] {
        assert_eq!(check(sql, Dialect::Postgres, true), Ok(()), "{sql}");
    }
    assert_eq!(check("SHOW CREATE TABLE users", Dialect::MySql, true), Ok(()));
    assert_eq!(check("SELECT 'a\\'; drop', `set` FROM t", Dialect::MySql, true), Ok(()));
    assert_eq!(check("PRAGMA table_info('users')", Dialect::Sqlite, true), Ok(()));
    assert_eq!(check("SELECT [delete] FROM t", Dialect::Sqlite, true), Ok(()));
}

#[test]
fn writes_are_refused_in_read_only_mode() {
    for sql in [
        "DELETE FROM users",
        "update users set admin = true",
        "WITH gone AS (DELETE FROM users RETURNING *) SELECT * FROM gone",
        "EXPLAIN ANALYZE DELETE FROM users",
        "SELECT * INTO copy FROM users",
        "SELECT * FROM users FOR UPDATE",
        "COPY (SELECT 1) TO PROGRAM 'id'",
        "SELECT pg_terminate_backend(1)",
        "SELECT \"pg_read_file\"('/etc/passwd')",
        "SELECT U&\"pg\\005Fread_file\"('x')",
        "SELECT set_config('default_transaction_read_only', 'off', false)",
    ] {
        assert!(refused(check(sql, Dialect::Postgres, true)), "{sql}");
    }
    assert!(refused(check(
        "SELECT * FROM t INTO OUTFILE '/tmp/x'",
        Dialect::MySql,
        true
    )));
    // `--x` is not a comment in MySQL, so what follows is read as code.
    assert!(refused(check("SELECT 1 --x INTO @a", Dialect::MySql, true)));
    assert!(refused(check("PRAGMA journal_mode = DELETE", Dialect::Sqlite, true)));
    assert!(refused(check("PRAGMA user_version(5)", Dialect::Sqlite, true)));
    assert!(refused(check("ATTACH 'x.db' AS x", Dialect::Sqlite, true)));
}

#[test]
fn scripts_split_only_at_top_level_semicolons() {
    for (sql, dialect, expected) in [
        (
            " SELECT 1;\n\nSELECT 2 ; ;\n-- done; really\n",
            Dialect::Postgres,
            vec!["SELECT 1", "SELECT 2"],
        ),
        (
            "SELECT 'a;''b', \"c;d\"; /* ; /* ; */ ; */ SELECT 'é;'",
            Dialect::Postgres,
            vec!["SELECT 'a;''b', \"c;d\"", "/* ; /* ; */ ; */ SELECT 'é;'"],
        ),
        (
            "SELECT $$;$$; SELECT $tag$ $$; $tag$; SELECT $1",
            Dialect::Postgres,
            vec!["SELECT $$;$$", "SELECT $tag$ $$; $tag$", "SELECT $1"],
        ),
        (
            "SELECT `a;b`, \"\\\";\"; # no; split\nSELECT 2",
            Dialect::MySql,
            vec!["SELECT `a;b`, \"\\\";\"", "# no; split\nSELECT 2"],
        ),
        ("SELECT [a;b]; 'x'", Dialect::Sqlite, vec!["SELECT [a;b]", "'x'"]),
    ] {
        assert_eq!(split(sql, dialect, false), Ok(expected), "{sql}");
    }
}

#[test]
fn every_statement_of_a_script_passes_the_read_only_guard_or_none_runs() {
    for (sql, dialect) in [
        ("SELECT 1; DROP TABLE users", Dialect::Postgres),
        ("SELECT 1; SELECT 2; COMMIT; SELECT 3", Dialect::Postgres),
        ("SELECT 1; END", Dialect::Postgres),
        ("SELECT 'a\\'; DROP TABLE users; --'", Dialect::Postgres),
        ("SELECT 1 # c\n; DELETE FROM t", Dialect::MySql),
        ("SELECT 1; SET SESSION TRANSACTION READ WRITE", Dialect::MySql),
        ("SELECT 1; PRAGMA user_version = 2", Dialect::Sqlite),
        ("SELECT 1; 'x'", Dialect::Sqlite),
    ] {
        assert!(refused(check(sql, dialect, true)), "{sql}");
    }
    assert_eq!(
        check("SELECT 1; DELETE FROM t", Dialect::Postgres, true),
        Err(StudioError::read_only(
            "Statement 2 of 2: Read-only mode only runs SELECT, WITH, SHOW, EXPLAIN, VALUES, TABLE statements."
        ))
    );
}

#[test]
fn scripts_that_cannot_be_read_or_are_too_long_are_refused_in_either_mode() {
    let long = "SELECT 1;".repeat(MAX_STATEMENTS + 1);
    for read_only in [true, false] {
        for (sql, dialect) in [
            ("SELECT 1 /*!; DELETE FROM t */", Dialect::MySql),
            ("SELECT 1 /*M!100100 ; DELETE FROM t */", Dialect::MySql),
            ("SELECT 1; SELECT 'unclosed", Dialect::Sqlite),
            (" ; -- nothing\n;", Dialect::Postgres),
            (long.as_str(), Dialect::Postgres),
        ] {
            assert!(
                matches!(check(sql, dialect, read_only), Err(StudioError::Invalid(_))),
                "{sql}"
            );
        }
    }
    assert_eq!(
        check(&"SELECT 1;".repeat(MAX_STATEMENTS), Dialect::Postgres, true),
        Ok(())
    );
    assert_eq!(check("DELETE FROM users;", Dialect::Postgres, false), Ok(()));
}

fn result(columns: &[&str], rows: Vec<Vec<Value>>, affected_rows: Option<u64>) -> Output {
    Output {
        columns: columns.iter().map(ToString::to_string).collect(),
        rows,
        affected_rows,
        ..Output::default()
    }
}

#[test]
fn a_script_shows_its_last_result_set_and_sums_the_writes() {
    let mut script = Script::default();
    script.expect(3);
    for output in [
        result(&[], vec![], Some(2)),
        result(&["id"], vec![], None),
        result(&[], vec![], Some(3)),
    ] {
        script.start_next();
        script.record(output);
    }
    let output = script.finish();
    assert_eq!(output.columns, ["id"]);
    assert_eq!(output.affected_rows, Some(5));
    assert_eq!(
        output.notice.as_deref(),
        Some("Executed 3 statements (showing result from statement 2).")
    );
}

#[test]
fn a_failed_script_names_the_statement() {
    let mut script = Script::default();
    script.expect(3);
    script.start_next();
    script.start_next();
    let error = StudioError::invalid("no such table: t");
    assert_eq!(
        script.explain(error, false).message(),
        "Statement 2 of 3 failed: no such table: t. The statements before it already ran."
    );
    assert_eq!(
        script.explain(StudioError::invalid("No."), true).message(),
        "Statement 2 of 3 failed: No."
    );
}

#[test]
fn mongo_commands_are_named_by_their_first_key() {
    let parsed = mongo::parse(r#"{"find": "users", "filter": {"age": 3}, "$db": "app"}"#, true).unwrap();
    assert_eq!(parsed.command.keys().next().map(String::as_str), Some("find"));
    assert_eq!(parsed.database.as_deref(), Some("app"));

    for query in [
        r#"{"delete": "users", "deletes": []}"#,
        r#"{"insert": "users", "find": "users"}"#,
        r#"{"aggregate": "users", "pipeline": [{"$out": "copy"}]}"#,
        r#"{"aggregate": "users", "pipeline": [{"$facet": {"a": [{"$merge": "copy"}]}}]}"#,
    ] {
        assert!(
            matches!(mongo::parse(query, true), Err(StudioError::ReadOnly(_))),
            "{query}"
        );
    }
    assert!(mongo::parse(r#"{"drop": "users"}"#, false).is_ok());
    assert!(matches!(
        mongo::parse("db.users.find()", true),
        Err(StudioError::Invalid(_))
    ));
}

#[test]
fn mongo_documents_become_a_table_of_plain_json() {
    let id = ObjectId::parse_str("65f000000000000000000001").unwrap();
    let output = table(
        vec![doc! { "name": "a", "_id": id }, doc! { "_id": id, "age": 9_i64 }],
        Limits::new(None, None),
    );

    assert_eq!(output.columns, ["_id", "name", "age"]);
    assert_eq!(output.rows[0], [json!(id.to_hex()), json!("a"), Value::Null]);
    assert_eq!(output.rows[1][2], json!(9));
    assert_eq!(json(Bson::Int64(i64::MAX)), json!(i64::MAX.to_string()));
}

#[test]
fn redis_read_only_mode_allows_only_reading_commands() {
    let commands = redis::parse("get \"a key\"", true).unwrap();
    assert_eq!(commands[0].words, [b"get".to_vec(), b"a key".to_vec()]);
    assert!(redis::parse("MEMORY USAGE k", true).is_ok());
    for command in [
        "SET a 1",
        "del a",
        "FLUSHALL",
        "KEYS *",
        "CONFIG GET requirepass",
        "MEMORY PURGE",
        "EVAL x 0",
    ] {
        assert!(
            matches!(redis::parse(command, true), Err(StudioError::ReadOnly(_))),
            "{command}"
        );
    }
    assert!(redis::parse("SET a 1", false).is_ok());
}

#[test]
fn limits_are_clamped() {
    let limits = Limits::new(Some(50_000), Some(3600));
    assert_eq!((limits.rows, limits.timeout.as_secs()), (1000, 30));
    let limits = Limits::new(None, None);
    assert_eq!((limits.rows, limits.timeout.as_secs()), (200, 10));
}

#[test]
fn results_stop_at_the_row_and_byte_caps() {
    let mut rows = Rows::new(Limits::new(Some(2), None));
    assert!(rows.push(vec![json!(1)]));
    assert!(rows.push(vec![json!(2)]));
    assert!(!rows.push(vec![json!(3)]));
    assert!(rows.truncated);

    let mut rows = Rows::new(Limits::new(Some(1000), None));
    let cell = "x".repeat(60_000);
    while rows.push(vec![json!(cell)]) {}
    assert!(rows.truncated);
    assert!(rows.rows.len() * cell.len() <= MAX_RESULT_BYTES);

    let mut rows = Rows::new(Limits::new(None, None));
    assert!(rows.push(vec![json!("é".repeat(100_000))]));
    assert!(rows.truncated);
    assert!(rows.rows[0][0].as_str().unwrap().len() < 70_000);
}

#[test]
fn engines_have_their_wire_names() {
    for (name, engine) in [
        ("postgres", DbEngine::Postgres),
        ("mysql", DbEngine::MySql),
        ("mariadb", DbEngine::MariaDb),
        ("mongodb", DbEngine::MongoDb),
        ("redis", DbEngine::Redis),
        ("libsql", DbEngine::LibSql),
    ] {
        assert_eq!(serde_json::to_value(engine).unwrap(), json!(name));
        assert_eq!(serde_json::from_value::<DbEngine>(json!(name)).unwrap(), engine);
    }
}

#[tokio::test]
async fn a_driver_failure_keeps_its_kind_across_the_rpc_and_hides_the_password() {
    // Nothing listens on port 1.
    let target = DbTarget {
        engine: DbEngine::Postgres,
        host: "127.0.0.1".into(),
        port: 1,
        database: None,
        user: None,
        password: Some("hunter2".into()),
    };
    let request = StudioQueryRequest {
        query: "SELECT 1".into(),
        read_only: true,
        limit: None,
        timeout_secs: Some(2),
    };
    let direct = query(&target, &request).await.unwrap_err();
    assert!(matches!(direct, StudioError::Unreachable(_)), "{direct:?}");

    let status = wire::serve(wire::query_request(&target, &request)).await.unwrap_err();
    assert_eq!(wire::error_from_status(&status), direct);
    assert!(!status.message().contains("hunter2"));
}

fn target(engine: DbEngine) -> DbTarget {
    DbTarget {
        engine,
        host: "127.0.0.1".into(),
        port: 1,
        database: Some("app_db".into()),
        user: None,
        password: None,
    }
}

#[test]
fn another_database_is_selected_only_by_a_plain_name() {
    for (engine, name) in [
        (DbEngine::MySql, "information_schema"),
        (DbEngine::Postgres, "app-2"),
        (DbEngine::MongoDb, "admin"),
        (DbEngine::Redis, "15"),
    ] {
        let mut selected = target(engine);
        selected.select_database(Some(name)).unwrap();
        assert_eq!(selected.database.as_deref(), Some(name));
    }

    let long = "a".repeat(65);
    for (engine, name) in [
        (DbEngine::MySql, "app; DROP DATABASE app"),
        (DbEngine::MariaDb, "a`b"),
        (DbEngine::Postgres, "a b"),
        (DbEngine::Postgres, long.as_str()),
        (DbEngine::MongoDb, "a.b"),
        (DbEngine::Redis, "app"),
        (DbEngine::Redis, "+1"),
        (DbEngine::LibSql, "other"),
    ] {
        let mut refused = target(engine);
        assert!(
            matches!(refused.select_database(Some(name)), Err(StudioError::Invalid(_))),
            "{name}"
        );
        assert_eq!(refused.database.as_deref(), Some("app_db"));
    }

    for empty in [None, Some("")] {
        let mut kept = target(DbEngine::MySql);
        kept.select_database(empty).unwrap();
        assert_eq!(kept.database.as_deref(), Some("app_db"));
    }
}

#[test]
fn a_schema_page_carries_the_databases_and_an_older_agent_sends_none() {
    use agent_proto::rpc::{DbSchemaPage, DbStudioResponse, DbStudioResult};

    let reply = |databases: Vec<String>| DbStudioResponse {
        result: Some(DbStudioResult::Schema(DbSchemaPage {
            database: Some("app_db".into()),
            databases,
            ..Default::default()
        })),
    };
    let page = wire::schema_page(DbEngine::MySql, reply(vec!["app_db".into(), "mysql".into()])).unwrap();
    assert_eq!(page.databases, ["app_db", "mysql"]);
    assert!(
        wire::schema_page(DbEngine::MySql, reply(Vec::new()))
            .unwrap()
            .databases
            .is_empty()
    );
}
