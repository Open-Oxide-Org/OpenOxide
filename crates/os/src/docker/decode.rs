//! JSON decoding that names the field it failed on.

use super::{DockerError, DockerResult};
use serde::de::DeserializeOwned;

/// Decodes exactly one JSON document; anything after it is an error.
pub fn decode<T: DeserializeOwned>(json: impl AsRef<[u8]>) -> DockerResult<T> {
    let mut reader = serde_json::Deserializer::from_slice(json.as_ref());
    let value = serde_path_to_error::deserialize(&mut reader).map_err(|error| {
        let path = error.path().to_string();
        DockerError::InvalidData(format!(
            "command output parsing failed: at `{path}`: {}",
            error.into_inner()
        ))
    })?;
    reader.end()?;
    Ok(value)
}
