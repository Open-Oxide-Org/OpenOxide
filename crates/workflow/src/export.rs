use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::graph::{GraphError, WorkflowGraph};
use crate::trigger::WorkflowTrigger;

/// The format version [`WorkflowExport`] writes and the only one it reads.
pub const EXPORT_SCHEMA_VERSION: u32 = 1;

const MAX_NAME_LENGTH: usize = 120;
const MAX_DESCRIPTION_LENGTH: usize = 500;

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ExportError {
    #[error("That is not a workflow export: {0}")]
    Malformed(String),
    #[error("This export uses schema version {found}; only version {EXPORT_SCHEMA_VERSION} can be imported.")]
    UnsupportedVersion { found: u32 },
    #[error("The workflow needs a name of at most {MAX_NAME_LENGTH} characters.")]
    InvalidName,
    #[error("The description can be at most {MAX_DESCRIPTION_LENGTH} characters.")]
    InvalidDescription,
    #[error(transparent)]
    Graph(#[from] GraphError),
}

/// A workflow in a portable form: no ids, run history or webhook secret, so it can move between workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowExport {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    pub trigger: WorkflowTrigger,
    pub graph: WorkflowGraph,
}

impl WorkflowExport {
    pub fn new(
        name: impl Into<String>,
        description: Option<String>,
        trigger: WorkflowTrigger,
        graph: WorkflowGraph,
    ) -> Self {
        Self {
            schema_version: EXPORT_SCHEMA_VERSION,
            name: name.into(),
            description,
            trigger,
            graph,
        }
    }

    /// Reads an export, refusing an unknown version, a bad name or a graph that could not run.
    pub fn parse(value: Value) -> Result<Self, ExportError> {
        if let Some(found) = value.get("schema_version").and_then(Value::as_u64)
            && found != u64::from(EXPORT_SCHEMA_VERSION)
        {
            return Err(ExportError::UnsupportedVersion {
                found: u32::try_from(found).unwrap_or(u32::MAX),
            });
        }
        let export: Self = serde_json::from_value(value).map_err(|error| ExportError::Malformed(error.to_string()))?;
        export.validate()?;

        Ok(export)
    }

    pub fn validate(&self) -> Result<(), ExportError> {
        if self.schema_version != EXPORT_SCHEMA_VERSION {
            return Err(ExportError::UnsupportedVersion {
                found: self.schema_version,
            });
        }
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME_LENGTH {
            return Err(ExportError::InvalidName);
        }
        if self
            .description
            .as_ref()
            .is_some_and(|text| text.chars().count() > MAX_DESCRIPTION_LENGTH)
        {
            return Err(ExportError::InvalidDescription);
        }

        Ok(self.graph.validate()?)
    }
}
