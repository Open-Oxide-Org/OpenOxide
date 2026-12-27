//! The object tree's statements against real servers. Each test runs when its variable holds
//! `host:port:password`, e.g. `STUDIO_POSTGRES=127.0.0.1:5432:secret cargo test --test
//! studio_objects_live -- --ignored`.

use app::services::studio;
use app::services::studio::objects::{ObjectKind, ObjectRef, StudioObject};
use host_runner::db_studio::{DbEngine, DbTarget, StudioQueryRequest, StudioQueryResult, query};

fn target(variable: &str, engine: DbEngine, user: &str, database: Option<&str>) -> DbTarget {
    let value = std::env::var(variable).unwrap_or_else(|_| panic!("set {variable}"));
    let mut parts = value.splitn(3, ':');
    DbTarget {
        engine,
        host: parts.next().unwrap().into(),
        port: parts.next().unwrap().parse().unwrap(),
        password: parts.next().filter(|password| !password.is_empty()).map(Into::into),
        user: Some(user.into()),
        database: database.map(Into::into),
    }
}

async fn run(target: &DbTarget, text: &str, read_only: bool) -> StudioQueryResult {
    let request = StudioQueryRequest {
        query: text.into(),
        read_only,
        limit: Some(1000),
        timeout_secs: Some(20),
    };
    query(target, &request)
        .await
        .unwrap_or_else(|error| panic!("{error}: {text}"))
}

async fn list(target: &DbTarget, kind: ObjectKind, name: Option<&str>, table: Option<&str>) -> Vec<StudioObject> {
    let statement = studio::objects::listing(target.engine, kind, name, table.map(|table| (table, None))).unwrap();
    studio::objects::objects(kind, &run(target, &statement, true).await.rows)
}

/// Lists, defines and drops one object the way the endpoints do.
async fn define_and_drop(target: &DbTarget, kind: ObjectKind, name: &str) {
    let wanted = ObjectRef {
        kind,
        name: name.into(),
        schema: None,
        table: None,
        id: None,
    };
    let object = studio::objects::find(list(target, kind, Some(name), None).await, &wanted)
        .unwrap_or_else(|| panic!("{kind:?} {name} is not listed"));
    if let Some(lookup) = studio::objects::definition(target.engine, &object) {
        let result = run(target, &lookup.statement, true).await;
        assert!(result.rows[0][lookup.column].as_str().is_some(), "{kind:?} {name}");
    }
    if kind == ObjectKind::Table {
        run(
            target,
            &studio::objects::truncate_statement(target.engine, &object).unwrap(),
            false,
        )
        .await;
    }
    run(
        target,
        &studio::objects::drop_statement(target.engine, &object).unwrap(),
        false,
    )
    .await;
    assert!(list(target, kind, Some(name), None).await.is_empty(), "{kind:?} {name}");
}

async fn exercise(target: DbTarget, setup: &[&str], objects: &[(ObjectKind, &str)]) {
    for statement in setup {
        run(&target, statement, false).await;
    }
    let columns = list(&target, ObjectKind::Column, None, Some("tree_t")).await;
    assert_eq!(
        columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>(),
        ["id", "label"]
    );
    for &kind in studio::objects::tree_kinds(target.engine) {
        list(&target, kind, None, None).await;
    }
    for &(kind, name) in objects {
        define_and_drop(&target, kind, name).await;
    }
}

const OBJECTS: [(ObjectKind, &str); 6] = [
    (ObjectKind::Trigger, "tree_trigger"),
    (ObjectKind::Function, "tree_function"),
    (ObjectKind::Procedure, "tree_procedure"),
    (ObjectKind::Index, "tree_index"),
    (ObjectKind::View, "tree_view"),
    (ObjectKind::Table, "tree_t"),
];

#[tokio::test]
#[ignore = "needs STUDIO_POSTGRES"]
async fn postgres() {
    let target = target("STUDIO_POSTGRES", DbEngine::Postgres, "postgres", Some("postgres"));
    let setup = [
        "CREATE TABLE tree_t (id INT PRIMARY KEY, label TEXT)",
        "CREATE INDEX tree_index ON tree_t (label)",
        "CREATE VIEW tree_view AS SELECT * FROM tree_t",
        "CREATE FUNCTION tree_function() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RETURN NEW; END $$",
        "CREATE TRIGGER tree_trigger BEFORE INSERT ON tree_t FOR EACH ROW EXECUTE FUNCTION tree_function()",
        "CREATE PROCEDURE tree_procedure(x INT) LANGUAGE sql AS 'SELECT 1'",
    ];
    exercise(target, &setup, &OBJECTS).await;
}

async fn mysql_like(variable: &str, engine: DbEngine) {
    let target = target(variable, engine, "root", Some("tree"));
    let setup = [
        "CREATE TABLE tree_t (id INT PRIMARY KEY, label VARCHAR(40))",
        "CREATE INDEX tree_index ON tree_t (label)",
        "CREATE VIEW tree_view AS SELECT * FROM tree_t",
        "CREATE FUNCTION tree_function() RETURNS INT DETERMINISTIC RETURN 1",
        "CREATE TRIGGER tree_trigger BEFORE INSERT ON tree_t FOR EACH ROW SET NEW.label = NEW.label",
        "CREATE PROCEDURE tree_procedure() SELECT 1",
    ];
    exercise(target, &setup, &OBJECTS).await;
}

#[tokio::test]
#[ignore = "needs STUDIO_MARIADB"]
async fn mariadb() {
    mysql_like("STUDIO_MARIADB", DbEngine::MariaDb).await;
}

#[tokio::test]
#[ignore = "needs STUDIO_MYSQL"]
async fn mysql() {
    mysql_like("STUDIO_MYSQL", DbEngine::MySql).await;
}

#[tokio::test]
#[ignore = "needs STUDIO_LIBSQL"]
async fn libsql() {
    let target = target("STUDIO_LIBSQL", DbEngine::LibSql, "admin", None);
    let setup = [
        "CREATE TABLE tree_t (id INTEGER PRIMARY KEY, label TEXT)",
        "CREATE INDEX tree_index ON tree_t (label)",
        "CREATE VIEW tree_view AS SELECT * FROM tree_t",
        "CREATE TRIGGER tree_trigger AFTER INSERT ON tree_t BEGIN SELECT 1; END",
    ];
    let objects: Vec<_> = OBJECTS
        .into_iter()
        .filter(|(kind, _)| !matches!(kind, ObjectKind::Function | ObjectKind::Procedure))
        .collect();
    exercise(target, &setup, &objects).await;
}
