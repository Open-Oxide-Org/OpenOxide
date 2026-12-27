use super::args::ApiArgs;
use crate::docker::{DockerError, DockerResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResponseShape {
    Raw,
    Array,
    CreatedId,
}

#[derive(Clone, Debug)]
pub struct ApiRequest {
    pub method: &'static str,
    pub path: String,
    pub body: Option<serde_json::Value>,
    pub response_shape: ResponseShape,
    pub start_created: bool,
}

impl ApiRequest {
    fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self {
            method,
            path: path.into(),
            body: None,
            response_shape: ResponseShape::Raw,
            start_created: false,
        }
    }

    fn body(mut self, body: serde_json::Value) -> Self {
        self.body = Some(body);
        self
    }

    fn shape(mut self, shape: ResponseShape) -> Self {
        self.response_shape = shape;
        self
    }
}

include!("dispatch.rs");
include!("containers.rs");
include!("resources.rs");
include!("services.rs");
include!("swarm.rs");
include!("helpers.rs");
