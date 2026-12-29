//! The panel's journal, systemd, disk and socket calls: typed `os` builders run here, directly,
//! as the agent's own user. Every input is validated again on this side, and dropping a call kills
//! what it started.

use agent_proto::Status;
use agent_proto::rpc::*;
use os::OsCli;
use os::disk::usage::UsageError;
use os::docker::DockerCli;
use os::docker::inventory;
use os::exec::{CommandExecutor, ExecError, LocalExecutor};
use os::journal::read_page;
use os::network::listening::read_sockets;
use os::package::{PackageQuery, detect_search_manager};
use os::service::units;
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Each call is under the panel's own limit for it, so the host's reason arrives first.
const READ_TIMEOUT: Duration = Duration::from_secs(19);
const INVENTORY_TIMEOUT: Duration = Duration::from_secs(24);
const DOCKER_TIMEOUT: Duration = Duration::from_secs(29);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(14);
const ACTION_TIMEOUT: Duration = Duration::from_secs(99);
/// Room left under the link's 4 MiB message limit, which JSON escaping eats into.
const JOURNAL_BYTES: usize = 3 << 20;
const TEXT_BYTES: usize = 512 << 10;

fn executor() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::contained())
}

/// What a command said when it failed, without the wrapper.
fn detail(error: ExecError) -> Status {
    match error {
        ExecError::CommandFailed { stderr, .. } if !stderr.trim().is_empty() => Status::internal(stderr.trim()),
        ExecError::IoCommand { program, source } if source.kind() == std::io::ErrorKind::NotFound => {
            Status::internal(format!("{program}: command not found"))
        }
        other => Status::internal(other.to_string()),
    }
}

async fn within<T>(limit: Duration, work: impl Future<Output = Result<T, Status>>) -> Result<T, Status> {
    tokio::time::timeout(limit, work)
        .await
        .map_err(|_| Status::deadline_exceeded("The host took too long to answer."))?
}

async fn require_systemd(executor: &CommandExecutor) -> Result<(), Status> {
    match OsCli::new(executor).dir("/run/systemd/system").exists().run().await {
        Ok(_) => Ok(()),
        Err(ExecError::CommandFailed { .. }) => Err(Status::failed_precondition("this host does not run systemd")),
        Err(error) => Err(detail(error)),
    }
}

/// Keeps the end, which is where a log says what happened.
fn tail(mut text: String) -> String {
    if text.len() > TEXT_BYTES {
        text.drain(..text.ceil_char_boundary(text.len() - TEXT_BYTES));
    }
    text
}

fn head(mut text: String) -> String {
    text.truncate(text.floor_char_boundary(TEXT_BYTES));
    text
}

pub(crate) async fn read_journal(query: JournalQuery) -> Result<JournalPage, Status> {
    let executor = executor();
    let journal = query
        .builder(&executor)
        .map_err(|error| Status::invalid_argument(error.to_string()))?;
    within(READ_TIMEOUT, async {
        let mut page = read_page(&executor, journal).await.map_err(detail)?;
        page.fit(JOURNAL_BYTES, query.after.is_some());
        Ok(page)
    })
    .await
}

pub(crate) async fn list_journal_units() -> Result<JournalUnitList, Status> {
    let executor = executor();
    within(READ_TIMEOUT, async {
        let units = OsCli::new(&executor).journal_units().run().await.map_err(detail)?;
        Ok(JournalUnitList {
            units: units.iter().map(|unit| unit.as_str().to_owned()).collect(),
        })
    })
    .await
}

pub(crate) async fn list_units(request: ListUnitsRequest) -> Result<UnitInventory, Status> {
    let executor = executor();
    within(INVENTORY_TIMEOUT, async {
        require_systemd(&executor).await?;
        units::read_inventory(&executor, request.kind, request.detail)
            .await
            .map_err(detail)
    })
    .await
}

pub(crate) async fn lookup_unit(request: LookupUnitRequest) -> Result<UnitDetails, Status> {
    let executor = executor();
    within(READ_TIMEOUT, async {
        require_systemd(&executor).await?;
        units::lookup(&executor, &request.name)
            .await
            .map_err(detail)?
            .ok_or_else(|| Status::not_found(request.name.as_str()))
    })
    .await
}

pub(crate) async fn read_unit(request: ReadUnitRequest) -> Result<UnitText, Status> {
    let executor = executor();
    within(INVENTORY_TIMEOUT, async {
        require_systemd(&executor).await?;
        let text = units::read_text(&executor, &request.name, request.text)
            .await
            .map_err(detail)?;
        Ok(UnitText {
            text: match request.text {
                UnitTextKind::File => head(text),
                UnitTextKind::Log => tail(text),
            },
        })
    })
    .await
}

pub(crate) async fn act_on_unit(request: ActOnUnitRequest) -> Result<(), Status> {
    let executor = executor();
    within(ACTION_TIMEOUT, async {
        require_systemd(&executor).await?;
        units::act(&executor, &request.name, request.verb).await.map_err(detail)
    })
    .await
}

pub(crate) async fn list_mounts() -> Result<MountList, Status> {
    let executor = executor();
    within(INVENTORY_TIMEOUT, async {
        let mounts = OsCli::new(&executor).disk().mount_usage().run().await.map_err(detail)?;
        Ok(MountList { mounts })
    })
    .await
}

/// The walk has its own time limit; dropping the call, as when the panel cancels, ends it.
pub(crate) async fn scan_folder(request: ScanFolderRequest) -> Result<FolderUsage, Status> {
    if !request.path.starts_with('/') || request.path.contains('\0') {
        return Err(Status::invalid_argument("the folder is not an absolute path"));
    }
    let executor = executor();
    OsCli::new(&executor)
        .disk()
        .folder_usage(request.path)
        .run_cancelled(&CancellationToken::new())
        .await
        .map_err(|error| match error {
            UsageError::NotAFolder => Status::not_found(error.to_string()),
            UsageError::Unsupported => Status::failed_precondition(error.to_string()),
            UsageError::Exec(error) => detail(error),
            UsageError::Cancelled | UsageError::Garbled => Status::internal(error.to_string()),
        })
}

pub(crate) async fn list_listening_sockets() -> Result<ListeningSocketList, Status> {
    let executor = executor();
    within(READ_TIMEOUT, async {
        let sockets = read_sockets(&executor).await.map_err(detail)?;
        Ok(ListeningSocketList { sockets })
    })
    .await
}

pub(crate) async fn search_packages(request: SearchPackagesRequest) -> Result<PackageMatchList, Status> {
    let query =
        PackageQuery::parse(&request.query).ok_or_else(|| Status::invalid_argument("that is not a package search"))?;
    let executor = executor();
    within(SEARCH_TIMEOUT, async {
        let manager = detect_search_manager(&executor)
            .await
            .ok_or_else(|| Status::failed_precondition("this host's packages cannot be searched"))?;
        let packages = OsCli::new(&executor)
            .package_api()
            .matches(manager, query)
            .run()
            .await
            .map_err(detail)?;
        Ok(PackageMatchList { packages })
    })
    .await
}

/// Refusals keep their words, and a vanished object its own code, so the panel reports them as it
/// does its own commands'.
pub(crate) async fn read_docker(request: ReadDockerRequest) -> Result<Inventory, Status> {
    let docker = DockerCli::from_executor(executor());
    within(DOCKER_TIMEOUT, async {
        inventory::read(&docker, request.kind).await.map_err(|error| {
            if inventory::vanished(&error) {
                return Status::not_found("Docker has no such object");
            }
            match error {
                ExecError::CommandFailed { ref stderr, .. } if !stderr.trim().is_empty() => {
                    Status::failed_precondition(stderr.trim())
                }
                other => Status::unavailable(other.to_string()),
            }
        })
    })
    .await
}

pub(crate) async fn read_firewall() -> Result<FirewallReading, Status> {
    let executor = executor();
    within(READ_TIMEOUT, async {
        let (probe, sockets) = tokio::join!(os::firewall::probe(&executor), read_sockets(&executor));
        Ok(FirewallReading {
            probe: probe.map_err(detail)?,
            // A host that cannot list sockets still has a firewall worth showing.
            sockets: sockets.unwrap_or_default(),
        })
    })
    .await
}
