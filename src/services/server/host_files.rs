//! Panel-managed files read and changed by the host itself. Every call returns `None` when the
//! server cannot take it (SSH route, no link in this process, an older agent, or a path outside the
//! agent's roots), and the caller then runs its own commands.

use agent_proto::message::StreamKind;
use std::time::Duration;

use agent_proto::rpc::{
    ApplyHostFilesRequest, HostFileChange, HostFileOp, HostFileRead, HostFilesContent, HostTreeEntry,
    ListHostTreeRequest, ReadHostFilesRequest,
};
use agent_proto::{AgentClient, Code, Status};

use crate::services::server::executor::ServerExecutor;

const TIMEOUT: Duration = Duration::from_secs(20);

async fn call<T, F>(
    executor: &ServerExecutor,
    kind: StreamKind,
    call: impl FnOnce(AgentClient) -> F,
) -> Option<Result<T, String>>
where
    F: Future<Output = Result<T, Status>>,
{
    match tokio::time::timeout(TIMEOUT, executor.typed(kind, call)).await {
        Ok(Some(Err(status))) if status.code() == Code::PermissionDenied => None,
        Ok(reply) => reply.map(|reply| reply.map_err(|status| status.message().to_string())),
        Err(_) => Some(Err("The host took too long to answer.".to_string())),
    }
}

/// A read of `path`, relative to the root, from its start.
pub fn whole(path: &str, max_bytes: u64) -> HostFileRead {
    HostFileRead {
        path: path.to_string(),
        max_bytes,
        ..Default::default()
    }
}

pub async fn read(
    executor: &ServerExecutor,
    root: &str,
    files: Vec<HostFileRead>,
) -> Option<Result<HostFilesContent, String>> {
    let request = ReadHostFilesRequest {
        root: root.to_string(),
        files,
    };
    call(executor, StreamKind::ReadHostFiles, async |client| {
        client.read_host_files(request).await
    })
    .await
}

pub async fn apply(
    executor: &ServerExecutor,
    root: &str,
    ops: Vec<HostFileOp>,
) -> Option<Result<Vec<HostFileChange>, String>> {
    let request = ApplyHostFilesRequest {
        root: root.to_string(),
        ops,
    };
    call(executor, StreamKind::ApplyHostFiles, async |client| {
        client.apply_host_files(request).await.map(|reply| reply.changes)
    })
    .await
}

pub async fn tree(executor: &ServerExecutor, root: &str, max_depth: u32) -> Option<Result<Vec<HostTreeEntry>, String>> {
    let request = ListHostTreeRequest {
        root: root.to_string(),
        max_depth,
    };
    call(executor, StreamKind::ListHostTree, async |client| {
        client.list_host_tree(request).await.map(|reply| reply.entries)
    })
    .await
}
