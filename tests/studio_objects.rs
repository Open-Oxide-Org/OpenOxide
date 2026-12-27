//! The studio's object tree: its statements on a real SQLite, and its endpoints against a stand-in `sqld`.

use app::models::{Project, Server, ServerTransport, Service, ServiceKind, ServiceStatus, User};
use app::services::studio;
use app::services::studio::objects::{ObjectKind, ObjectRef, StudioObject};
use host_runner::db_studio::DbEngine;
use host_runner::db_studio::sql::{Dialect, check};
use laravel::db::{self, AssertSqlSafe, Row};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const LITE: DbEngine = DbEngine::LibSql;

async fn run(statement: &str) -> laravel::Result<Vec<Row>> {
    db::default_connection()?
        .query(AssertSqlSafe(statement.to_string()))
        .select()
        .await
}

/// A listing's rows as the studio's drivers would hand them over.
async fn list(kind: ObjectKind, name: Option<&str>, table: Option<&str>) -> laravel::Result<Vec<StudioObject>> {
    let statement = studio::objects::listing(LITE, kind, name, table.map(|table| (table, None))).unwrap();
    let mut rows = Vec::new();
    for row in run(&statement).await? {
        let mut cells = Vec::new();
        for index in 0..row.len() {
            cells.push(match row.try_get::<Option<i64>>(index) {
                Ok(number) => json!(number),
                Err(_) => json!(row.try_get::<Option<String>>(index)?),
            });
        }
        rows.push(cells);
    }
    Ok(studio::objects::objects(kind, &rows))
}

fn named(kind: ObjectKind, name: &str) -> ObjectRef {
    ObjectRef {
        kind,
        name: name.into(),
        schema: None,
        table: None,
        id: None,
    }
}

async fn one(kind: ObjectKind, name: &str) -> laravel::Result<StudioObject> {
    Ok(studio::objects::find(list(kind, Some(name), None).await?, &named(kind, name)).expect("listed"))
}

/// A table whose name would end a quoted identifier or a literal if it were pasted in.
const AWKWARD: &str = r#"odd"name'; DROP TABLE keep; --"#;

#[laravel::test]
async fn sqlite_objects_are_listed_defined_emptied_and_dropped(_app: Application) -> laravel::Result<()> {
    let quoted = format!("\"{}\"", AWKWARD.replace('"', "\"\""));
    run(&format!(
        "CREATE TABLE {quoted} (id INTEGER PRIMARY KEY, label TEXT UNIQUE)"
    ))
    .await?;
    run("CREATE TABLE keep (id INTEGER)").await?;
    run(&format!("CREATE INDEX odd_label ON {quoted} (label)")).await?;
    run(&format!("CREATE VIEW odd_view AS SELECT * FROM {quoted}")).await?;
    run(&format!(
        "CREATE TRIGGER odd_trigger AFTER INSERT ON {quoted} BEGIN SELECT 1; END"
    ))
    .await?;
    run(&format!("INSERT INTO {quoted} (label) VALUES ('a')")).await?;

    let columns = list(ObjectKind::Column, None, Some(AWKWARD)).await?;
    assert_eq!(
        columns
            .iter()
            .map(|column| (column.name.as_str(), column.detail.as_deref()))
            .collect::<Vec<_>>(),
        [("id", Some("INTEGER")), ("label", Some("TEXT"))]
    );

    let constraint = list(ObjectKind::Index, None, None)
        .await?
        .into_iter()
        .find(|index| index.name.starts_with("sqlite_autoindex"))
        .expect("the UNIQUE constraint's index");
    assert!(!constraint.droppable);
    assert_eq!(studio::objects::drop_statement(LITE, &constraint), None);

    for (kind, name) in [
        (ObjectKind::View, "odd_view"),
        (ObjectKind::Index, "odd_label"),
        (ObjectKind::Trigger, "odd_trigger"),
        (ObjectKind::Table, AWKWARD),
    ] {
        let object = one(kind, name).await?;
        let lookup = studio::objects::definition(LITE, &object).unwrap();
        check(&lookup.statement, Dialect::Sqlite, true).unwrap();
        let defined: String = run(&lookup.statement).await?[0].try_get(lookup.column)?;
        assert!(defined.starts_with("CREATE"), "{defined}");
    }

    let table = one(ObjectKind::Table, AWKWARD).await?;
    run(&studio::objects::truncate_statement(LITE, &table).unwrap()).await?;
    assert!(run(&format!("SELECT * FROM {quoted}")).await?.is_empty());

    for (kind, name) in [
        (ObjectKind::Trigger, "odd_trigger"),
        (ObjectKind::Index, "odd_label"),
        (ObjectKind::View, "odd_view"),
        (ObjectKind::Table, AWKWARD),
    ] {
        let object = one(kind, name).await?;
        run(&studio::objects::drop_statement(LITE, &object).unwrap()).await?;
        assert!(list(kind, Some(name), None).await?.is_empty(), "{name}");
    }
    assert_eq!(one(ObjectKind::Table, "keep").await?.name, "keep");
    Ok(())
}

#[test]
fn every_lookup_passes_the_read_only_guard() {
    let engines = [
        (DbEngine::Postgres, Dialect::Postgres),
        (DbEngine::MySql, Dialect::MySql),
        (DbEngine::MariaDb, Dialect::MySql),
        (DbEngine::LibSql, Dialect::Sqlite),
    ];
    let hostile = "x'; DROP TABLE users; --\\";
    for (engine, dialect) in engines {
        for &kind in
            studio::objects::tree_kinds(engine)
                .iter()
                .chain(&[ObjectKind::Table, ObjectKind::View, ObjectKind::Column])
        {
            let statement =
                studio::objects::listing(engine, kind, Some(hostile), Some((hostile, Some(hostile)))).unwrap();
            assert!(!statement.contains("users"), "{statement}");
            check(&statement, dialect, true).unwrap_or_else(|error| panic!("{error}: {statement}"));

            let object = StudioObject {
                kind,
                name: hostile.into(),
                schema: Some("s".into()),
                table: Some("t".into()),
                id: Some("7".into()),
                detail: None,
                droppable: true,
            };
            if let Some(lookup) = studio::objects::definition(engine, &object) {
                check(&lookup.statement, dialect, true).unwrap_or_else(|error| panic!("{error}: {}", lookup.statement));
            }
            if let Some(statement) = studio::objects::drop_statement(engine, &object) {
                assert_eq!(check(&statement, dialect, false), Ok(()));
                assert!(check(&statement, dialect, true).is_err(), "{statement}");
            }
        }
    }
    assert!(studio::objects::tree_kinds(DbEngine::Redis).is_empty());
    assert!(!studio::objects::tree_kinds(DbEngine::LibSql).contains(&ObjectKind::Function));
}

#[test]
fn drops_follow_each_engine() {
    let object = |kind, detail: &str| StudioObject {
        kind,
        name: "n".into(),
        schema: Some("s".into()),
        table: Some("t".into()),
        id: None,
        detail: (!detail.is_empty()).then(|| detail.into()),
        droppable: true,
    };
    let drop = |engine, kind, detail: &str| studio::objects::drop_statement(engine, &object(kind, detail)).unwrap();
    let (pg, my) = (DbEngine::Postgres, DbEngine::MySql);
    assert_eq!(drop(pg, ObjectKind::View, "m"), r#"DROP MATERIALIZED VIEW "s"."n""#);
    assert_eq!(drop(pg, ObjectKind::Trigger, ""), r#"DROP TRIGGER "n" ON "s"."t""#);
    assert_eq!(
        drop(pg, ObjectKind::Function, "integer"),
        r#"DROP FUNCTION "s"."n"(integer)"#
    );
    assert_eq!(drop(my, ObjectKind::Index, ""), "DROP INDEX `n` ON `s`.`t`");
    assert_eq!(drop(my, ObjectKind::Procedure, ""), "DROP PROCEDURE `s`.`n`");
    assert_eq!(
        studio::objects::truncate_statement(pg, &object(ObjectKind::Table, "r")).unwrap(),
        r#"TRUNCATE TABLE "s"."n""#
    );
    assert_eq!(
        studio::objects::truncate_statement(pg, &object(ObjectKind::View, "v")),
        None
    );
}

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Studio",
        email: email,
        password: "password123",
    })
    .await
}

async fn database(owner: &User, port: u16) -> laravel::Result<Service> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: "node",
        host: "10.0.0.7",
        agent_token: Some("s3cret"),
    })
    .await?;
    update!(server {
        is_local: Some(true),
        transport: ServerTransport::Auto,
    })
    .await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "data",
        slug: "data",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "db",
        kind: ServiceKind::Database,
        db_kind: Some("libsql"),
        db_password_encrypted: Some("s3cret"),
        port: i32::from(port),
    })
    .await?;
    update!(service {
        status: ServiceStatus::Running,
        external_port: Some(i32::from(port)),
    })
    .await?;
    Ok(service)
}

/// Answers statements containing `needle` with `rows`.
async fn answer(sqld: &MockServer, needle: &str, rows: Value) {
    let body = json!({ "results": [{ "type": "ok", "response": { "type": "execute", "result": {
        "cols": [{ "name": "a" }, { "name": "b" }, { "name": "c" }, { "name": "d" }, { "name": "e" }, { "name": "f" }],
        "rows": rows,
        "affected_row_count": 0,
    } } }] });
    Mock::given(method("POST"))
        .and(path("/v2/pipeline"))
        .and(body_string_contains(needle))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(sqld)
        .await;
}

fn table_row(name: &str) -> Value {
    let nil = json!({ "type": "null" });
    json!([[{ "type": "text", "value": name }, nil, nil, nil, nil, { "type": "integer", "value": "1" }]])
}

async fn sent(sqld: &MockServer) -> String {
    let requests = sqld.received_requests().await.unwrap_or_default();
    requests
        .iter()
        .map(|request| String::from_utf8_lossy(&request.body).into_owned())
        .collect()
}

#[laravel::test]
async fn the_owner_drops_and_empties_what_the_catalog_lists(app: Application) -> laravel::Result<()> {
    let owner = user("tree@example.com").await?;
    let sqld = MockServer::start().await;
    answer(&sqld, "type = 'table'", table_row("users")).await;
    answer(&sqld, "DROP TABLE", json!([])).await;
    answer(&sqld, "DELETE FROM", json!([])).await;
    let service = database(&owner, sqld.address().port()).await?;
    let base = format!("/services/{}/studio", service.id);

    app.post(format!("{base}/truncations"))
        .acting_as(&owner)
        .json(json!({ "kind": "table", "name": "users" }))
        .await
        .assert_no_content();
    app.delete(format!("{base}/objects"))
        .acting_as(&owner)
        .json(json!({ "kind": "table", "name": "users" }))
        .await
        .assert_no_content();

    let sent = sent(&sqld).await;
    assert!(sent.contains(r#"DELETE FROM \"users\""#), "{sent}");
    assert!(sent.contains(r#"DROP TABLE \"users\""#), "{sent}");
    Ok(())
}

#[laravel::test]
async fn an_object_the_catalog_does_not_have_is_not_dropped(app: Application) -> laravel::Result<()> {
    let owner = user("gone@example.com").await?;
    let sqld = MockServer::start().await;
    answer(&sqld, "sqlite_master", json!([])).await;
    let service = database(&owner, sqld.address().port()).await?;

    app.delete(format!("/services/{}/studio/objects", service.id))
        .acting_as(&owner)
        .json(json!({ "kind": "table", "name": "users\"; DROP TABLE x; --" }))
        .await
        .assert_not_found();
    assert!(!sent(&sqld).await.contains("DROP"));
    Ok(())
}

#[laravel::test]
async fn another_user_reaches_no_object(app: Application) -> laravel::Result<()> {
    let owner = user("mine@example.com").await?;
    let other = user("theirs@example.com").await?;
    let sqld = MockServer::start().await;
    let service = database(&owner, sqld.address().port()).await?;
    let base = format!("/services/{}/studio", service.id);

    app.get(format!("{base}/objects"))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.get(format!("{base}/definition?kind=table&name=users"))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.delete(format!("{base}/objects"))
        .acting_as(&other)
        .json(json!({ "kind": "table", "name": "users" }))
        .await
        .assert_forbidden();
    assert!(sent(&sqld).await.is_empty());
    Ok(())
}
