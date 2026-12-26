use crate::docker::{DockerResult, client::DockerCli};

pub struct TasksHandle<'a> {
    cli: &'a DockerCli,
}

impl<'a> TasksHandle<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self { cli }
    }

    /// The `docker inspect` call for these tasks, without running it.
    pub fn inspect_args(task_ids: &[String]) -> Vec<String> {
        ["inspect", "--type", "task"]
            .into_iter()
            .map(String::from)
            .chain(task_ids.iter().cloned())
            .collect()
    }

    pub async fn inspect_all(&self, task_ids: &[String]) -> DockerResult<Vec<crate::docker::TaskInspect>> {
        if task_ids.is_empty() {
            return Ok(Vec::new());
        }
        let out = self.cli.run(Self::inspect_args(task_ids)).await?;
        Ok(serde_json::from_str(&out.stdout)?)
    }
}
