use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::services::deploy::EnvFile;

/// `PUT` replaces every variable.
#[derive(Deserialize)]
pub struct ReplaceVariables {
    pub variables: BTreeMap<String, String>,
}

/// `PATCH` sets the given keys and removes those sent as `null`.
#[derive(Deserialize)]
pub struct PatchVariables {
    pub variables: BTreeMap<String, Option<String>>,
}

#[derive(Serialize)]
pub struct VariablesResource {
    pub keys: Vec<String>,
    /// Only for a token with the `secrets` scope.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<BTreeMap<String, String>>,
}

impl VariablesResource {
    pub fn new(text: &str, with_values: bool) -> Self {
        let variables = EnvFile::parse(text).named();
        Self {
            keys: variables.keys().cloned().collect(),
            variables: with_values.then_some(variables),
        }
    }
}
