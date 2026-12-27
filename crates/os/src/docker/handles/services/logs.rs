use crate::docker::{DockerExitStatus, DockerResult, DockerStreamEvent, macros::docker_cmd};
use tokio::sync::mpsc;

docker_cmd! {
    pub struct ServiceLogsBuilder(name) = ["service", "logs"], api, [run, into_command] {
        flag follow = "--follow";
        flag timestamps = "--timestamps";
        value since = "--since";
        /// Drops the `service.slot.taskid |` prefix of every line.
        flag no_task_ids = "--no-task-ids";
        value tail = "--tail";
    }
}

impl ServiceLogsBuilder<'_> {
    pub async fn stream(self, sender: mpsc::Sender<DockerStreamEvent>) -> DockerResult<DockerExitStatus> {
        self.cli.execute_stream(&self.full_args(), sender).await
    }
}
