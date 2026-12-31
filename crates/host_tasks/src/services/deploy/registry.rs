use crate::{DeployError, retry};
use os::docker::DockerCli;

pub async fn docker_login(docker: &DockerCli, host: &str, username: &str, password: &str) -> Result<(), String> {
    let system = docker.system();
    retry::transient(|| {
        // Docker Hub is the CLI's default and rejects its own host name here.
        let mut login = system.login().username(username).password(password);
        if host != "docker.io" {
            login = login.registry(host);
        }
        login.run()
    })
    .await
    .map_err(DeployError::Login)?;
    Ok(())
}
