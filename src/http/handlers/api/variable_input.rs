//! Variable bodies are read from the raw bytes: the input middleware trims strings and turns empty
//! ones into `null`, which would alter a secret or remove a variable meant to be empty.

use std::collections::BTreeMap;

use laravel::prelude::*;
use laravel::validation::invalid;
use serde::de::DeserializeOwned;

use crate::http::dto::api::variables::ReplaceVariables;
use crate::services::deploy::EnvFile;

pub fn exact_json<T: DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let body = request.content().map(|body| body.as_ref()).unwrap_or_default();
    match serde_json::from_slice(body) {
        Ok(input) => Ok(input),
        // The parser's message can quote the value it choked on.
        Err(_) => invalid!(variables => "Send a JSON object with a `variables` map of names to strings."),
    }
}

pub fn env_text(input: ReplaceVariables) -> laravel::Result<String> {
    let changes: BTreeMap<_, _> = input
        .variables
        .into_iter()
        .map(|(key, value)| (key, Some(value)))
        .collect();
    match EnvFile::edit("", &changes) {
        Ok(text) => Ok(text),
        Err(error) => invalid!(variables => error),
    }
}
