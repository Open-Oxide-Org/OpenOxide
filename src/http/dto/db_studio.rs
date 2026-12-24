use host_runner::db_studio::{SchemaPage, SchemaRequest, StudioQueryRequest};
use serde::Serialize;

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
