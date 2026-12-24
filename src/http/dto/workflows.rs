use laravel::validation::Sometimes;
use serde_json::Value;

use crate::models::Workflow;

#[laravel::input]
pub struct SaveWorkflow {
    #[validate(required, max_length(120))]
    pub name: String,
    #[validate(max_length(500))]
    pub description: Option<String>,
}

unique_name_per_user!(
    SaveWorkflow,
    Workflow,
    "workflow",
    "A workflow with this name already exists."
);

/// A field the request leaves out keeps its value. `trigger` and `graph` are checked against the
/// workflow crate's types by the handler.
#[laravel::input]
pub struct UpdateWorkflow {
    #[validate(required, max_length(120))]
    pub name: Sometimes<String>,
    #[validate(max_length(500))]
    pub description: Sometimes<Option<String>>,
    pub enabled: Sometimes<bool>,
    pub trigger: Sometimes<Value>,
    pub graph: Sometimes<Value>,
}

unique_name_per_user!(
    UpdateWorkflow,
    Workflow,
    "workflow",
    "A workflow with this name already exists."
);

#[laravel::input]
#[validate(authenticated)]
pub struct RunWorkflowInput {
    /// Becomes `{{trigger.*}}` for the run.
    pub payload: Option<Value>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct CreateWorkflowFromTemplate {
    #[validate(required)]
    pub template: String,
    pub service_id: Option<u64>,
}

/// The JSON of an export, checked against the workflow crate's schema by the action.
#[laravel::input]
#[validate(authenticated)]
pub struct ImportWorkflow {
    pub export: Value,
}
