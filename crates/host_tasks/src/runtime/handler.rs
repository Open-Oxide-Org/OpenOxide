//! The contract every task's request implements.

use std::future::Future;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::HostTask;

/// A request, what it does on the machine, and the report it ends with.
pub trait Handler: Into<HostTask> {
    type Report: Serialize + DeserializeOwned;

    /// Runs inside a task, where [`ctx`](crate::ctx) and [`emit`](crate::emit) work.
    fn handle(self) -> impl Future<Output = Result<Self::Report, String>> + Send;
}
