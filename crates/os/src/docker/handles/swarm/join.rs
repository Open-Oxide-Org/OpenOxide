use crate::docker::macros::docker_cmd;
use crate::docker::{
    DockerOutput, DockerResult,
    client::DockerCli,
    core::{ArgBuilder, types::SwarmRole},
};

pub struct SwarmJoinBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
    remote: Option<String>,
}

impl<'a> SwarmJoinBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["swarm", "join"]),
            remote: None,
        }
    }

    pub fn remote(mut self, remote: impl Into<String>) -> Self {
        self.remote = Some(remote.into());
        self
    }

    pub async fn run(mut self) -> DockerResult<DockerOutput> {
        if let Some(r) = self.remote.take() {
            self.args.push(r);
        }
        self.cli.execute(&self.args).await
    }
}
crate::impl_builder_opts!(SwarmJoinBuilder);

docker_cmd! {
    impl SwarmJoinBuilder {
        value token = "--token";
        value advertise_addr = "--advertise-addr";
        value listen_addr = "--listen-addr";
        display data_path_port(u16) = "--data-path-port";
    }
}

pub struct SwarmJoinTokenBuilder<'a> {
    cli: &'a DockerCli,
    api: bool,
}

impl<'a> SwarmJoinTokenBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self { cli, api: false }
    }
    pub fn api(mut self) -> Self {
        self.api = true;
        self
    }

    /// The CLI arguments that read, or with `rotate` replace, the token for `role`.
    pub fn args(role: SwarmRole, rotate: bool) -> Vec<String> {
        let mut args = ArgBuilder::cmd(&["swarm", "join-token"]);
        if rotate {
            args.flag("--rotate");
        }
        args.flag("--quiet");
        args.push(role.to_string());
        args.build()
    }

    pub async fn get(&self, role: SwarmRole) -> DockerResult<String> {
        if self.api {
            return swarm_token(self.cli, role, false).await;
        }
        let out = self.cli.run(Self::args(role, false)).await?;
        Ok(out.stdout.trim().to_string())
    }

    pub async fn rotate(&self, role: SwarmRole) -> DockerResult<String> {
        if self.api {
            return swarm_token(self.cli, role, true).await;
        }
        let out = self.cli.run(Self::args(role, true)).await?;
        Ok(out.stdout.trim().to_string())
    }
}

async fn swarm_token(cli: &DockerCli, role: SwarmRole, rotate: bool) -> DockerResult<String> {
    let swarm = cli.api_get_json("/swarm").await?;
    if rotate {
        let version = super::swarm_version(&swarm)?;
        let spec = swarm["Spec"].clone();
        cli.api_json_request(
            &format!(
                "/swarm/update?version={version}&rotateWorkerToken={}&rotateManagerToken={}",
                role.to_string() == "worker",
                role.to_string() == "manager"
            ),
            spec,
        )
        .await?;
    }
    let swarm = cli.api_get_json("/swarm").await?;
    let key = if role.to_string() == "manager" {
        "Manager"
    } else {
        "Worker"
    };
    super::required_text(&swarm["JoinTokens"][key], "join token")
}
