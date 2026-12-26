//! The catalog statements behind the studio's object tree, for each SQL engine.
//!
//! Nothing a client sends is ever written into a statement as it is: lookups carry names as hex
//! literals, and `DROP`/`TRUNCATE` are built from what the catalog answered with, quoted.

use host_runner::db_studio::DbEngine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Trigger,
    Function,
    Procedure,
    Column,
}

/// Which object is meant, as the listing described it.
#[derive(Clone, Debug)]
pub struct ObjectRef {
    pub kind: ObjectKind,
    pub name: String,
    pub schema: Option<String>,
    /// The table an index or trigger belongs to.
    pub table: Option<String>,
    /// Tells PostgreSQL's overloaded routines apart.
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StudioObject {
    pub kind: ObjectKind,
    pub name: String,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub id: Option<String>,
    /// A column's type, a routine's arguments, a trigger's event or a relation's catalog kind.
    pub detail: Option<String>,
    /// `false` for what only exists as part of a constraint.
    pub droppable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Postgres,
    MySql,
    Sqlite,
}

fn family(engine: DbEngine) -> Option<Family> {
    match engine {
        DbEngine::Postgres => Some(Family::Postgres),
        DbEngine::MySql | DbEngine::MariaDb => Some(Family::MySql),
        DbEngine::LibSql => Some(Family::Sqlite),
        DbEngine::MongoDb | DbEngine::Redis => None,
    }
}

/// The kinds the tree groups besides tables and views, which the schema listing already has.
pub fn tree_kinds(engine: DbEngine) -> &'static [ObjectKind] {
    match family(engine) {
        Some(Family::Postgres | Family::MySql) => &[
            ObjectKind::Index,
            ObjectKind::Trigger,
            ObjectKind::Function,
            ObjectKind::Procedure,
        ],
        Some(Family::Sqlite) => &[ObjectKind::Index, ObjectKind::Trigger],
        None => &[],
    }
}

/// A string literal no content can break out of.
fn literal(value: &str, family: Family) -> String {
    let hex: String = value.bytes().map(|byte| format!("{byte:02x}")).collect();
    match family {
        Family::Postgres => format!("convert_from(decode('{hex}', 'hex'), 'UTF8')"),
        Family::MySql => format!("CONVERT(X'{hex}' USING utf8mb4)"),
        Family::Sqlite => format!("CAST(X'{hex}' AS TEXT)"),
    }
}

fn quote(name: &str, family: Family) -> String {
    let mark = if family == Family::MySql { '`' } else { '"' };
    format!("{mark}{}{mark}", name.replace(mark, &format!("{mark}{mark}")))
}

fn qualified(schema: Option<&str>, name: &str, family: Family) -> String {
    match schema {
        Some(schema) => format!("{}.{}", quote(schema, family), quote(name, family)),
        None => quote(name, family),
    }
}

/// The databases the schema listing shows: the connection's own, or every user one without it.
fn mysql_schemas(column: &str) -> String {
    format!(
        "(DATABASE() IS NULL AND {column} NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') \
         OR {column} = DATABASE())"
    )
}

const PG_USER_SCHEMAS: &str = "n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'";

/// A statement answering `name, schema, table, id, detail, droppable` rows. `name` narrows it to
/// one object; `table` is the one whose columns are asked for. `None` when the engine has no such thing.
pub fn listing(
    engine: DbEngine,
    kind: ObjectKind,
    name: Option<&str>,
    table: Option<(&str, Option<&str>)>,
) -> Option<String> {
    let family = family(engine)?;
    let is = |column: &str| name.map_or_else(String::new, |name| format!(" AND {column} = {}", literal(name, family)));
    Some(match family {
        Family::Postgres => match kind {
            ObjectKind::Table | ObjectKind::View => {
                let kinds = if kind == ObjectKind::Table {
                    "'r', 'p', 'f'"
                } else {
                    "'v', 'm'"
                };
                format!(
                    "SELECT c.relname, n.nspname, NULL, NULL, c.relkind::text, true FROM pg_catalog.pg_class c \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     WHERE c.relkind IN ({kinds}) AND {PG_USER_SCHEMAS}{} ORDER BY 2, 1",
                    is("c.relname")
                )
            }
            ObjectKind::Index => format!(
                "SELECT i.relname, n.nspname, c.relname, NULL, \
                 CASE WHEN x.indisprimary THEN 'primary key' WHEN x.indisunique THEN 'unique' ELSE '' END, \
                 NOT EXISTS (SELECT 1 FROM pg_catalog.pg_constraint k WHERE k.conindid = x.indexrelid) \
                 AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits h WHERE h.inhrelid = x.indexrelid) \
                 FROM pg_catalog.pg_index x JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid \
                 JOIN pg_catalog.pg_class c ON c.oid = x.indrelid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE {PG_USER_SCHEMAS}{} ORDER BY 2, 1",
                is("i.relname")
            ),
            ObjectKind::Trigger => format!(
                "SELECT g.tgname, n.nspname, c.relname, NULL, NULL, true FROM pg_catalog.pg_trigger g \
                 JOIN pg_catalog.pg_class c ON c.oid = g.tgrelid \
                 JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE NOT g.tgisinternal AND {PG_USER_SCHEMAS}{} ORDER BY 2, 1, 3",
                is("g.tgname")
            ),
            ObjectKind::Function | ObjectKind::Procedure => {
                let prokind = if kind == ObjectKind::Function { "f" } else { "p" };
                format!(
                    "SELECT p.proname, n.nspname, NULL, p.oid::text, \
                     pg_catalog.pg_get_function_identity_arguments(p.oid), true FROM pg_catalog.pg_proc p \
                     JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
                     WHERE p.prokind = '{prokind}' AND {PG_USER_SCHEMAS} AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_depend d \
                     WHERE d.classid = 'pg_catalog.pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e'){} \
                     ORDER BY 2, 1, 5",
                    is("p.proname")
                )
            }
            ObjectKind::Column => {
                let (table, schema) = table?;
                format!(
                    "SELECT a.attname, n.nspname, c.relname, NULL, \
                     pg_catalog.format_type(a.atttypid, a.atttypmod), false FROM pg_catalog.pg_class c \
                     JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                     JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
                     WHERE c.relname = {} AND n.nspname = {} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
                    literal(table, family),
                    literal(schema.unwrap_or("public"), family)
                )
            }
        },
        Family::MySql => match kind {
            ObjectKind::Table | ObjectKind::View => {
                let kinds = if kind == ObjectKind::Table {
                    "<> 'VIEW'"
                } else {
                    "= 'VIEW'"
                };
                format!(
                    "SELECT table_name, table_schema, NULL, NULL, table_type, 1 FROM information_schema.tables \
                     WHERE {} AND table_type {kinds}{} ORDER BY table_name",
                    mysql_schemas("table_schema"),
                    is("table_name")
                )
            }
            ObjectKind::Index => format!(
                "SELECT index_name, table_schema, table_name, NULL, \
                 IF(index_name = 'PRIMARY', 'primary key', IF(MIN(non_unique) = 0, 'unique', '')), \
                 index_name <> 'PRIMARY' FROM information_schema.statistics WHERE {}{} \
                 GROUP BY table_schema, table_name, index_name ORDER BY index_name, table_name",
                mysql_schemas("table_schema"),
                is("index_name")
            ),
            ObjectKind::Trigger => format!(
                "SELECT trigger_name, trigger_schema, event_object_table, NULL, \
                 CONCAT(action_timing, ' ', event_manipulation), 1 FROM information_schema.triggers \
                 WHERE {}{} ORDER BY trigger_name",
                mysql_schemas("trigger_schema"),
                is("trigger_name")
            ),
            ObjectKind::Function | ObjectKind::Procedure => {
                let routine = if kind == ObjectKind::Function {
                    "FUNCTION"
                } else {
                    "PROCEDURE"
                };
                format!(
                    "SELECT routine_name, routine_schema, NULL, NULL, NULL, 1 FROM information_schema.routines \
                     WHERE {} AND routine_type = '{routine}'{} ORDER BY routine_name",
                    mysql_schemas("routine_schema"),
                    is("routine_name")
                )
            }
            ObjectKind::Column => {
                let (table, schema) = table?;
                let schema = schema.map_or_else(|| "DATABASE()".to_string(), |schema| literal(schema, family));
                format!(
                    "SELECT column_name, table_schema, table_name, NULL, column_type, 0 \
                     FROM information_schema.columns WHERE table_schema = {schema} AND table_name = {} \
                     ORDER BY ordinal_position",
                    literal(table, family)
                )
            }
        },
        Family::Sqlite => {
            let master = |kind: &str, droppable: &str| {
                format!(
                    "SELECT name, NULL, CASE WHEN type IN ('index', 'trigger') THEN tbl_name END, NULL, NULL, \
                     {droppable} FROM sqlite_master WHERE type = '{kind}' AND name NOT LIKE 'sqlite!_%' ESCAPE '!'\
                     {} ORDER BY name",
                    is("name")
                )
            };
            match kind {
                ObjectKind::Table => master("table", "1"),
                ObjectKind::View => master("view", "1"),
                ObjectKind::Trigger => master("trigger", "1"),
                // The indexes a constraint made have no statement, and cannot be dropped.
                ObjectKind::Index => format!(
                    "SELECT name, NULL, tbl_name, NULL, NULL, sql IS NOT NULL FROM sqlite_master \
                     WHERE type = 'index'{} ORDER BY name",
                    is("name")
                ),
                ObjectKind::Column => {
                    let (table, _) = table?;
                    format!(
                        "SELECT name, NULL, NULL, NULL, type, 0 FROM pragma_table_xinfo({}) ORDER BY cid",
                        literal(table, family)
                    )
                }
                ObjectKind::Function | ObjectKind::Procedure => return None,
            }
        }
    })
}

fn text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

/// The objects a [`listing`] answered with.
pub fn objects(kind: ObjectKind, rows: &[Vec<Value>]) -> Vec<StudioObject> {
    rows.iter()
        .filter_map(|row| {
            Some(StudioObject {
                kind,
                name: text(row.first())?,
                schema: text(row.get(1)),
                table: text(row.get(2)),
                id: text(row.get(3)),
                detail: text(row.get(4)).filter(|detail| !detail.is_empty()),
                droppable: match row.get(5) {
                    Some(Value::Bool(value)) => *value,
                    other => text(other).is_some_and(|value| value != "0"),
                },
            })
        })
        .collect()
}

/// The one listed object the reference means.
pub fn find(found: Vec<StudioObject>, wanted: &ObjectRef) -> Option<StudioObject> {
    let same = |given: &Option<String>, listed: &Option<String>| given.is_none() || given == listed;
    let mut matches = found.into_iter().filter(|object| {
        object.name == wanted.name
            && same(&wanted.schema, &object.schema)
            && same(&wanted.table, &object.table)
            && same(&wanted.id, &object.id)
    });
    let first = matches.next()?;
    // A name alone that fits several objects picks none of them.
    matches.next().is_none().then_some(first)
}

/// Where a definition statement answers: the column of its first row.
pub struct Definition {
    pub statement: String,
    pub column: usize,
}

/// How to read the statement that made `object`, which must come from the catalog.
/// `None` for PostgreSQL tables, which have no such lookup.
pub fn definition(engine: DbEngine, object: &StudioObject) -> Option<Definition> {
    let family = family(engine)?;
    let name = literal(&object.name, family);
    let (statement, column) = match family {
        Family::Postgres => {
            let schema = literal(object.schema.as_deref()?, family);
            let relation = format!(
                "pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = {schema} AND c.relname = "
            );
            let statement = match object.kind {
                ObjectKind::View => format!("SELECT pg_catalog.pg_get_viewdef(c.oid, true) FROM {relation}{name}"),
                ObjectKind::Index => format!("SELECT pg_catalog.pg_get_indexdef(c.oid) FROM {relation}{name}"),
                ObjectKind::Trigger => {
                    let table = literal(object.table.as_deref()?, family);
                    format!(
                        "SELECT pg_catalog.pg_get_triggerdef(g.oid, true) FROM pg_catalog.pg_trigger g \
                         JOIN pg_catalog.pg_class c ON c.oid = g.tgrelid \
                         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                         WHERE g.tgname = {name} AND n.nspname = {schema} AND c.relname = {table}"
                    )
                }
                ObjectKind::Function | ObjectKind::Procedure => {
                    let oid: u32 = object.id.as_deref()?.parse().ok()?;
                    format!("SELECT pg_catalog.pg_get_functiondef({oid})")
                }
                ObjectKind::Table | ObjectKind::Column => return None,
            };
            (statement, 0)
        }
        Family::MySql => {
            let target = qualified(object.schema.as_deref(), &object.name, family);
            match object.kind {
                ObjectKind::Table => (format!("SHOW CREATE TABLE {target}"), 1),
                ObjectKind::View => (format!("SHOW CREATE VIEW {target}"), 1),
                ObjectKind::Trigger => (format!("SHOW CREATE TRIGGER {target}"), 2),
                ObjectKind::Function => (format!("SHOW CREATE FUNCTION {target}"), 2),
                ObjectKind::Procedure => (format!("SHOW CREATE PROCEDURE {target}"), 2),
                ObjectKind::Index => {
                    let table = literal(object.table.as_deref()?, family);
                    let schema = object
                        .schema
                        .as_deref()
                        .map_or_else(|| "DATABASE()".to_string(), |schema| literal(schema, family));
                    (
                        format!(
                            "SELECT CONCAT('CREATE ', IF(MIN(non_unique) = 0, 'UNIQUE ', ''), 'INDEX `', \
                             REPLACE(index_name, '`', '``'), '` ON `', REPLACE(table_name, '`', '``'), '` (', \
                             GROUP_CONCAT(COALESCE(CONCAT('`', REPLACE(column_name, '`', '``'), '`'), '(expression)') \
                             ORDER BY seq_in_index SEPARATOR ', '), ')') FROM information_schema.statistics \
                             WHERE table_schema = {schema} AND table_name = {table} AND index_name = {name} \
                             GROUP BY table_name, index_name"
                        ),
                        0,
                    )
                }
                ObjectKind::Column => return None,
            }
        }
        Family::Sqlite => {
            let kind = match object.kind {
                ObjectKind::Table => "table",
                ObjectKind::View => "view",
                ObjectKind::Index => "index",
                ObjectKind::Trigger => "trigger",
                ObjectKind::Function | ObjectKind::Procedure | ObjectKind::Column => return None,
            };
            (
                format!("SELECT sql FROM sqlite_master WHERE type = '{kind}' AND name = {name}"),
                0,
            )
        }
    };
    Some(Definition { statement, column })
}

/// The statement that drops `object`, which must come from the catalog.
pub fn drop_statement(engine: DbEngine, object: &StudioObject) -> Option<String> {
    let family = family(engine)?;
    if !object.droppable {
        return None;
    }
    let schema = object.schema.as_deref();
    let target = qualified(schema, &object.name, family);
    let on_table = || Some(qualified(schema, object.table.as_deref()?, family));
    let detail = object.detail.as_deref().unwrap_or_default();
    Some(match object.kind {
        ObjectKind::Table if family == Family::Postgres && detail == "f" => format!("DROP FOREIGN TABLE {target}"),
        ObjectKind::Table => format!("DROP TABLE {target}"),
        ObjectKind::View if family == Family::Postgres && detail == "m" => format!("DROP MATERIALIZED VIEW {target}"),
        ObjectKind::View => format!("DROP VIEW {target}"),
        ObjectKind::Index if family == Family::MySql => {
            format!("DROP INDEX {} ON {}", quote(&object.name, family), on_table()?)
        }
        ObjectKind::Index => format!("DROP INDEX {target}"),
        ObjectKind::Trigger if family == Family::Postgres => {
            format!("DROP TRIGGER {} ON {}", quote(&object.name, family), on_table()?)
        }
        ObjectKind::Trigger => format!("DROP TRIGGER {target}"),
        ObjectKind::Function | ObjectKind::Procedure => {
            let routine = if object.kind == ObjectKind::Function {
                "FUNCTION"
            } else {
                "PROCEDURE"
            };
            match family {
                Family::Postgres => format!("DROP {routine} {target}({detail})"),
                Family::MySql => format!("DROP {routine} {target}"),
                Family::Sqlite => return None,
            }
        }
        ObjectKind::Column => return None,
    })
}

/// The statement that empties `object`, a table from the catalog. SQLite has no `TRUNCATE`.
pub fn truncate_statement(engine: DbEngine, object: &StudioObject) -> Option<String> {
    let family = family(engine)?;
    if object.kind != ObjectKind::Table {
        return None;
    }
    let target = qualified(object.schema.as_deref(), &object.name, family);
    Some(match family {
        Family::Sqlite => format!("DELETE FROM {target}"),
        Family::Postgres | Family::MySql => format!("TRUNCATE TABLE {target}"),
    })
}
