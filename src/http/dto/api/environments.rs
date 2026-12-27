use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::models::Environment;

/// Unlike the web form's input, no rule here reads the database: that would answer about a record
/// before the handler has checked it belongs to the token's workspace.
#[laravel::input]
#[validate(authenticated)]
pub struct StoreEnvironment {
    #[validate(required, max_length(60))]
    pub name: String,
    #[validate(max_length(500))]
    pub description: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct PatchEnvironment {
    #[validate(required, max_length(60))]
    pub name: Sometimes<String>,
    #[validate(max_length(500))]
    pub description: Sometimes<Option<String>>,
}

#[derive(Serialize)]
pub struct EnvironmentResource {
    pub id: u64,
    pub project_id: u64,
    pub name: String,
    pub description: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl From<Environment> for EnvironmentResource {
    fn from(environment: Environment) -> Self {
        Self {
            id: environment.id,
            project_id: environment.project_id,
            name: environment.name,
            description: environment.description,
            created_at: environment.created_at,
            updated_at: environment.updated_at,
        }
    }
}
