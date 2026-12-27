use host_runner::db_studio::{SchemaPage, SchemaRequest, StudioQueryRequest};
use serde::Serialize;

use crate::services::studio::objects::{ObjectKind, ObjectRef, StudioObject};

#[laravel::input]
#[validate(authenticated)]
pub struct StudioQuery {
    #[validate(required, max_length(100_000))]
    pub query: String,
    /// Another database of the same server; the service's own when empty.
    pub database: Option<String>,
    /// Which database of a compose stack or application; the first when empty.
    pub target: Option<String>,
    /// Writing has to be asked for.
    pub read_only: Option<bool>,
    pub limit: Option<u32>,
    pub timeout_secs: Option<u32>,
}

impl StudioQuery {
    pub fn into_request(self) -> StudioQueryRequest {
        StudioQueryRequest {
            query: self.query,
            read_only: self.read_only.unwrap_or(true),
            limit: self.limit,
            timeout_secs: self.timeout_secs,
        }
    }
}

#[laravel::query]
pub struct StudioSchemaQuery {
    pub database: Option<String>,
    pub target: Option<String>,
    pub pattern: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

impl StudioSchemaQuery {
    pub fn into_request(self) -> SchemaRequest {
        SchemaRequest {
            pattern: self.pattern,
            cursor: self.cursor,
            limit: self.limit,
        }
    }
}

/// How the panel reached the database.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectedVia {
    Agent,
    Direct,
}

#[derive(Serialize)]
pub struct StudioSchema {
    #[serde(flatten)]
    pub page: SchemaPage,
    pub connected_via: ConnectedVia,
}

#[laravel::query]
pub struct StudioObjectsQuery {
    pub database: Option<String>,
    pub target: Option<String>,
    /// Asks for this table's columns instead of the tree.
    pub table: Option<String>,
    pub schema: Option<String>,
}

#[laravel::query]
pub struct StudioDefinitionQuery {
    pub database: Option<String>,
    pub target: Option<String>,
    pub kind: String,
    pub name: String,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub id: Option<String>,
}

/// An object to drop or empty.
#[laravel::input]
#[validate(authenticated)]
pub struct StudioObjectForm {
    pub database: Option<String>,
    pub target: Option<String>,
    #[validate(required)]
    pub kind: String,
    #[validate(required, max_length(255))]
    pub name: String,
    pub schema: Option<String>,
    pub table: Option<String>,
    pub id: Option<String>,
}

impl StudioObjectForm {
    pub fn object(&self) -> Option<ObjectRef> {
        object_ref(&self.kind, &self.name, &self.schema, &self.table, &self.id)
    }
}

impl StudioDefinitionQuery {
    pub fn object(&self) -> Option<ObjectRef> {
        object_ref(&self.kind, &self.name, &self.schema, &self.table, &self.id)
    }
}

fn object_ref(
    kind: &str,
    name: &str,
    schema: &Option<String>,
    table: &Option<String>,
    id: &Option<String>,
) -> Option<ObjectRef> {
    let kind: ObjectKind = serde_json::from_value(kind.into()).ok()?;
    let given = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    Some(ObjectRef {
        kind,
        name: name.to_string(),
        schema: given(schema),
        table: given(table),
        id: given(id),
    })
}

#[derive(Serialize)]
pub struct StudioObjects {
    pub objects: Vec<StudioObject>,
    /// Some kind has more objects than one reply carries.
    pub truncated: bool,
    /// Kinds the database refused to list.
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
pub struct StudioDefinition {
    pub definition: String,
}
