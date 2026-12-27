use crate::docker::{
    DockerCli, DockerError, DockerOutput, DockerResult, NetworkInspect, VolumeInspect, core::ArgBuilder,
};

pub use network::{
    DockerNetworkPruneBuilder, NetworkConnectBuilder, NetworkCreate, NetworkDisconnectBuilder, NetworkQuery,
    NetworkRemoveBuilder, NetworkResource, NetworkRmBuilder,
};
pub use volume::{
    DockerVolumePruneBuilder, VolumeCreate, VolumeQuery, VolumeRemoveBuilder, VolumeResource, VolumeRmBuilder,
};

pub struct NetworkHandle<'a>(pub(crate) &'a DockerCli);

impl<'a> NetworkHandle<'a> {
    pub fn list(&self) -> NetworkQuery<'_> {
        NetworkQuery::new(self.0)
    }
    pub fn create(&self, name: impl Into<String>) -> NetworkCreate<'_> {
        NetworkCreate::new(self.0, name)
    }
    pub fn prune(&self) -> DockerNetworkPruneBuilder<'_> {
        DockerNetworkPruneBuilder::new(self.0)
    }
    pub fn rm(&self, name: impl Into<String>) -> NetworkRmBuilder<'_> {
        NetworkRmBuilder::new(self.0, name)
    }
    pub fn connect(&self, network: impl Into<String>, container: impl Into<String>) -> NetworkConnectBuilder<'_> {
        NetworkConnectBuilder::new(self.0, network, container)
    }
    pub fn disconnect(&self, network: impl Into<String>, container: impl Into<String>) -> NetworkDisconnectBuilder<'_> {
        NetworkDisconnectBuilder::new(self.0, network, container)
    }
    pub fn inspect_cmd(&self, name: impl Into<String>) -> NetworkInspectBuilder<'_> {
        NetworkInspectBuilder::new(self.0, name)
    }
    pub async fn inspect(&self, name: impl AsRef<str>) -> DockerResult<crate::docker::NetworkInspect> {
        let out = self.0.run(["network", "inspect", name.as_ref()]).await?;
        let mut json: Vec<crate::docker::NetworkInspect> = crate::docker::decode(&out.stdout)?;
        Ok(json.pop().unwrap_or_default())
    }

    pub async fn inspect_raw(&self, name: impl AsRef<str>) -> DockerResult<serde_json::Value> {
        let out = self.0.run(["network", "inspect", name.as_ref()]).await?;
        let mut json: Vec<serde_json::Value> = crate::docker::decode(&out.stdout)?;
        Ok(json.pop().unwrap_or_default())
    }
}

pub struct NetworkInspectBuilder<'a> {
    cli: &'a DockerCli,
    name: String,
    args: ArgBuilder,
    more_names: Vec<String>,
}

impl<'a> NetworkInspectBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        Self {
            cli,
            name: name.into(),
            args: ArgBuilder::cmd(&["network", "inspect"]),
            more_names: Vec::new(),
        }
    }

    /// Adds further networks (names or IDs) to the same call.
    pub fn networks(mut self, ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.more_names.extend(ids.into_iter().map(Into::into));
        self
    }

    fn full_args(&self) -> ArgBuilder {
        let mut args = self.args.clone();
        args.push(&self.name);
        args.push_all(self.more_names.clone());
        args
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        single_target_in_api_mode(&self.args, &self.more_names)?;
        self.cli.execute(&self.full_args()).await
    }

    /// Every requested network, decoded.
    pub async fn list(self) -> DockerResult<Vec<NetworkInspect>> {
        crate::docker::parse_json_lines(&self.run().await?.stdout)
    }
}

crate::impl_builder_opts!(NetworkInspectBuilder);

impl crate::exec::script::IntoCommand for NetworkInspectBuilder<'_> {
    fn build_str(&self) -> String {
        self.full_args().preview()
    }
}

/// CLI only: the Engine API inspects one volume per request.
pub struct VolumeInspectBuilder<'a> {
    cli: &'a DockerCli,
    args: ArgBuilder,
}

impl<'a> VolumeInspectBuilder<'a> {
    pub(crate) fn new(cli: &'a DockerCli, name: impl Into<String>) -> Self {
        let mut args = ArgBuilder::cmd(&["volume", "inspect"]);
        args.push(name.into());
        Self { cli, args }
    }

    /// Adds further volumes to the same call.
    pub fn volumes(mut self, names: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.args
            .push_all(names.into_iter().map(Into::into).collect::<Vec<String>>());
        self
    }

    pub async fn run(self) -> DockerResult<DockerOutput> {
        self.cli.execute(&self.args).await
    }

    /// Every requested volume, decoded.
    pub async fn list(self) -> DockerResult<Vec<VolumeInspect>> {
        crate::docker::parse_json_lines(&self.run().await?.stdout)
    }
}

crate::impl_cli_builder_opts!(VolumeInspectBuilder);

impl crate::exec::script::IntoCommand for VolumeInspectBuilder<'_> {
    fn build_str(&self) -> String {
        self.args.preview()
    }
}

/// The Engine API reads only the first target, which would silently drop the rest.
pub(crate) fn single_target_in_api_mode(args: &ArgBuilder, more: &[String]) -> DockerResult<()> {
    if args.api && !more.is_empty() {
        return Err(DockerError::Docker(
            "several targets in one call only work with the docker CLI; remove .api()".into(),
        ));
    }
    Ok(())
}

pub struct VolumeHandle<'a>(pub(crate) &'a DockerCli);

impl<'a> VolumeHandle<'a> {
    pub fn list(&self) -> VolumeQuery<'_> {
        VolumeQuery::new(self.0)
    }
    pub fn create(&self, name: impl Into<String>) -> VolumeCreate<'_> {
        VolumeCreate::new(self.0, name)
    }
    pub fn prune(&self) -> DockerVolumePruneBuilder<'_> {
        DockerVolumePruneBuilder::new(self.0)
    }
    pub fn rm(&self, name: impl Into<String>) -> VolumeRmBuilder<'_> {
        VolumeRmBuilder::new(self.0, name)
    }
    pub fn inspect_cmd(&self, name: impl Into<String>) -> VolumeInspectBuilder<'_> {
        VolumeInspectBuilder::new(self.0, name)
    }
    pub async fn inspect(&self, name: impl AsRef<str>) -> DockerResult<crate::docker::VolumeInspect> {
        let out = self.0.run(["volume", "inspect", name.as_ref()]).await?;
        let mut json: Vec<crate::docker::VolumeInspect> = crate::docker::decode(&out.stdout)?;
        Ok(json.pop().unwrap_or_default())
    }

    pub async fn inspect_raw(&self, name: impl AsRef<str>) -> DockerResult<serde_json::Value> {
        let out = self.0.run(["volume", "inspect", name.as_ref()]).await?;
        let mut json: Vec<serde_json::Value> = crate::docker::decode(&out.stdout)?;
        Ok(json.pop().unwrap_or_default())
    }
}

pub mod network;
pub mod volume;
