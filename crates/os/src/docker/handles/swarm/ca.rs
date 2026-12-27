use crate::docker::macros::docker_cmd;
use crate::docker::{
    DockerError, DockerOutput, DockerResult, api::parse_duration_ns, client::DockerCli, core::ArgBuilder,
};

pub struct SwarmCaBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
}

impl<'a> SwarmCaBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli) -> Self {
        Self {
            cli,
            args: ArgBuilder::cmd(&["swarm", "ca"]),
        }
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        if self.args.api {
            return self.run_api().await;
        }
        self.cli.execute(&self.args).await
    }

    async fn run_api(self) -> DockerResult<DockerOutput> {
        let built = self.args.clone().build();
        let rotate = built.iter().any(|arg| arg == "--rotate");
        let swarm = self.cli.api_get_json("/swarm").await?;
        // Without flags the CLI only prints the current root certificate.
        if built.len() == 2 {
            return Ok(DockerOutput {
                status: crate::exec::ExecExitStatus::Api(200),
                stdout: super::required_text(&swarm["TLSInfo"]["TrustRoot"], "root certificate")?,
                stderr: String::new(),
            });
        }
        if rotate && !built.iter().any(|arg| arg == "--detach") {
            return Err(DockerError::Docker(
                "Docker Engine API mode does not wait for a CA rotation; add .detach()".into(),
            ));
        }
        let version = super::swarm_version(&swarm)?;
        let mut spec = swarm["Spec"].clone();
        let mut flags = built.iter().skip(2);
        while let Some(flag) = flags.next() {
            let mut value = || {
                flags
                    .next()
                    .ok_or_else(|| DockerError::Docker(format!("flag {flag} needs a value")))
            };
            match flag.as_str() {
                "--rotate" => {
                    let force = spec["CAConfig"]["ForceRotate"].as_u64().unwrap_or(0);
                    spec["CAConfig"]["ForceRotate"] = serde_json::json!(force + 1);
                }
                "--detach" => {}
                "--cert-expiry" => spec["CAConfig"]["NodeCertExpiry"] = serde_json::json!(parse_duration_ns(value()?)?),
                "--external-ca" => {
                    let url = value()?
                        .split(',')
                        .find_map(|part| part.strip_prefix("url="))
                        .ok_or_else(|| DockerError::Docker("--external-ca needs url=".into()))?;
                    spec["CAConfig"]["ExternalCAs"] = serde_json::json!([{"Protocol": "cfssl", "URL": url}]);
                }
                "--ca-cert" => {
                    spec["CAConfig"]["SigningCACert"] = serde_json::json!(tokio::fs::read_to_string(value()?).await?)
                }
                "--ca-key" => {
                    spec["CAConfig"]["SigningCAKey"] = serde_json::json!(tokio::fs::read_to_string(value()?).await?)
                }
                other => return Err(DockerError::Docker(format!("unmapped swarm ca flag {other}"))),
            }
        }
        self.cli
            .api_json_request(&format!("/swarm/update?version={version}"), spec)
            .await
    }
}
crate::impl_builder_opts!(SwarmCaBuilder);

docker_cmd! {
    impl SwarmCaBuilder {
        flag rotate = "--rotate";
        flag detach = "--detach";
        value cert_expiry = "--cert-expiry";
        value external_ca = "--external-ca";
        value ca_cert = "--ca-cert";
        value ca_key = "--ca-key";
    }
}
