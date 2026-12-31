//! A server's services and timers, read from systemd each time. Nothing is stored.

use agent_proto::message::StreamKind;
use std::collections::HashMap;
use std::time::Duration;

use agent_proto::rpc::{ActOnUnitRequest, ListUnitsRequest, LookupUnitRequest, ReadUnitRequest};
use agent_proto::{AgentClient, Code, Status};
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::service::units::{self, lookup, read_inventory};
use os::service::{
    ActiveState, EnableState, TimerTime, UnitDetail, UnitDetails, UnitInventory, UnitKind, UnitName, UnitTextKind,
    UnitVerb,
};
use serde::Serialize;
use tokio::time::timeout;

use crate::config::update::Update;
use crate::models::Server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::{Inspected, failure};
use crate::services::server::protected_units::{Protection, UnitAction, Verdict, protection_of_any, verdict};

const READ_TIMEOUT: Duration = Duration::from_secs(25);
/// A stop waits for the unit's own stop timeout, 90 seconds by default.
const ACTION_TIMEOUT: Duration = Duration::from_secs(100);
const UNAVAILABLE: &str = "Not available on this host: it does not run systemd.";

#[derive(Debug, thiserror::Error)]
pub enum SystemdError {
    #[error("{UNAVAILABLE}")]
    NotSystemd,
    #[error("This server has no unit named {0}.")]
    NotFound(String),
    #[error("{0}")]
    Protected(String),
    #[error("{0}")]
    Unacknowledged(String),
    #[error("{0}")]
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Unit {
    pub name: String,
    pub description: String,
    pub active_state: ActiveState,
    pub sub_state: String,
    pub enable_state: EnableState,
    pub memory_bytes: Option<u64>,
    pub restarts: Option<u32>,
    pub uptime_seconds: Option<u64>,
    pub protection: Option<Protection>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Units {
    pub units: Vec<Unit>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Timer {
    #[serde(flatten)]
    pub unit: Unit,
    pub activates: Option<String>,
    pub next: Option<TimerTime>,
    pub last: Option<TimerTime>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Timers {
    pub timers: Vec<Timer>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Text {
    pub text: String,
}

fn panel_unit() -> String {
    laravel::config().section::<Update>().service.clone()
}

fn failed(error: ExecError) -> SystemdError {
    SystemdError::Failed(failure(&error))
}

async fn within<T>(limit: Duration, work: impl Future<Output = Result<T, SystemdError>>) -> Result<T, SystemdError> {
    timeout(limit, work)
        .await
        .map_err(|_| SystemdError::Failed("The server did not answer in time.".into()))?
}

async fn connect(server: &Server) -> Result<CommandExecutor, SystemdError> {
    let executor = ServerExecutor::new(server)
        .map_err(SystemdError::Failed)?
        .script_executor()
        .await
        .map_err(SystemdError::Failed)?;
    match OsCli::new(&executor).dir("/run/systemd/system").exists().run().await {
        Ok(_) => Ok(executor),
        Err(ExecError::CommandFailed { .. }) => Err(SystemdError::NotSystemd),
        Err(error) => Err(failed(error)),
    }
}

/// The host's own answer when it can give one.
async fn typed<T, F>(
    server: &Server,
    kind: StreamKind,
    call: impl FnOnce(AgentClient) -> F,
) -> Result<Option<T>, SystemdError>
where
    F: Future<Output = Result<T, Status>>,
{
    let executor = ServerExecutor::new(server).map_err(SystemdError::Failed)?;
    executor
        .typed(kind, call)
        .await
        .transpose()
        .map_err(|status| match status.code() {
            Code::FailedPrecondition => SystemdError::NotSystemd,
            Code::NotFound => SystemdError::NotFound(status.message().to_owned()),
            _ => SystemdError::Failed(status.message().to_owned()),
        })
}

async fn inventory(server: &Server, kind: UnitKind, detail: UnitDetail) -> Result<UnitInventory, SystemdError> {
    let request = ListUnitsRequest { kind, detail };
    if let Some(inventory) = typed(server, StreamKind::ListUnits, async |client| {
        client.list_units(request).await
    })
    .await?
    {
        return Ok(inventory);
    }
    let executor = connect(server).await?;
    read_inventory(&executor, kind, detail).await.map_err(failed)
}

fn unit(details: UnitDetails, boot_age: Option<u64>, panel_unit: &str) -> Unit {
    let running = matches!(details.active_state, ActiveState::Active | ActiveState::Reloading);
    let uptime_seconds = match (running, details.active_since_usec, boot_age) {
        (true, Some(since), Some(age)) => Some(age.saturating_sub(since / 1_000_000)),
        _ => None,
    };
    let names = std::iter::once(&details.id).chain(&details.names).map(String::as_str);
    Unit {
        protection: protection_of_any(names, panel_unit),
        name: details.id,
        description: details.description,
        active_state: details.active_state,
        sub_state: details.sub_state,
        enable_state: details.enable_state,
        memory_bytes: details.memory_bytes,
        restarts: details.restarts,
        uptime_seconds,
    }
}

fn inspected<T>(result: Result<T, SystemdError>) -> Inspected<T> {
    match result {
        Ok(report) => Inspected::Ready { report },
        Err(error) => Inspected::Unavailable {
            reason: error.to_string(),
        },
    }
}

/// Services, failed ones first.
pub async fn units(server: &Server, detail: UnitDetail) -> Inspected<Units> {
    let read = async {
        let UnitInventory { units, boot_age, .. } = inventory(server, UnitKind::Service, detail).await?;
        let panel = panel_unit();
        let mut units: Vec<Unit> = units.into_iter().map(|d| unit(d, boot_age, &panel)).collect();
        units.sort_by_cached_key(|unit| (unit.active_state != ActiveState::Failed, unit.name.to_lowercase()));
        Ok(Units { units })
    };
    inspected(within(READ_TIMEOUT, read).await)
}

pub async fn timers(server: &Server, detail: UnitDetail) -> Inspected<Timers> {
    let read = async {
        let UnitInventory {
            units,
            timers,
            boot_age,
        } = inventory(server, UnitKind::Timer, detail).await?;
        let mut schedule: HashMap<_, _> = timers.into_iter().map(|entry| (entry.unit.clone(), entry)).collect();
        let panel = panel_unit();
        let mut timers: Vec<Timer> = units
            .into_iter()
            .map(|d| {
                let entry = schedule.remove(&d.id);
                let (activates, next, last) = entry.map_or((None, None, None), |e| (e.activates, e.next, e.last));
                Timer {
                    unit: unit(d, boot_age, &panel),
                    activates,
                    next,
                    last,
                }
            })
            .collect();
        timers.sort_by_cached_key(|t| (t.unit.active_state != ActiveState::Failed, t.unit.name.to_lowercase()));
        Ok(Timers { timers })
    };
    inspected(within(READ_TIMEOUT, read).await)
}

/// The names a unit goes by, or `NotFound`.
async fn names(server: &Server, name: &UnitName) -> Result<UnitDetails, SystemdError> {
    let request = LookupUnitRequest { name: name.clone() };
    let found = typed(server, StreamKind::LookupUnit, async |client| {
        client.lookup_unit(request).await
    })
    .await;
    match found {
        Ok(Some(details)) => Ok(details),
        Ok(None) => {
            let executor = connect(server).await?;
            lookup(&executor, name)
                .await
                .map_err(failed)?
                .ok_or_else(|| SystemdError::NotFound(name.as_str().to_string()))
        }
        Err(error) => Err(error),
    }
}

pub async fn act(server: &Server, name: &UnitName, action: UnitAction, acknowledged: bool) -> Result<(), SystemdError> {
    let panel = panel_unit();
    // Refused by name before the host is asked, then again under every alias it reports.
    let check = |protection| match verdict(action, name, protection) {
        Verdict::Refused(reason) => Err(SystemdError::Protected(reason)),
        Verdict::NeedsAcknowledgement(warning) if !acknowledged => Err(SystemdError::Unacknowledged(warning)),
        Verdict::Allowed | Verdict::NeedsAcknowledgement(_) => Ok(()),
    };
    check(protection_of_any([name.as_str()], &panel))?;

    let run = async {
        let found = names(server, name).await?;
        let names = std::iter::once(&found.id).chain(&found.names).map(String::as_str);
        check(protection_of_any(names, &panel))?;

        let verb = match action {
            UnitAction::Start => UnitVerb::Start,
            UnitAction::Stop => UnitVerb::Stop,
            UnitAction::Restart => UnitVerb::Restart,
            UnitAction::Reload => UnitVerb::Reload,
            UnitAction::Enable => UnitVerb::Enable,
            UnitAction::Disable => UnitVerb::Disable,
        };
        let request = ActOnUnitRequest {
            name: name.clone(),
            verb,
        };
        if typed(server, StreamKind::ActOnUnit, async |client| {
            client.act_on_unit(request).await
        })
        .await?
        .is_none()
        {
            let executor = connect(server).await?;
            units::act(&executor, name, verb).await.map_err(failed)?;
        }
        Ok(())
    };
    within(ACTION_TIMEOUT, run).await
}

async fn text(server: &Server, name: &UnitName, kind: UnitTextKind) -> Result<Text, SystemdError> {
    let read = async {
        let request = ReadUnitRequest {
            name: name.clone(),
            text: kind,
        };
        if let Some(reply) = typed(server, StreamKind::ReadUnit, async |client| {
            client.read_unit(request).await
        })
        .await?
        {
            return Ok(Text { text: reply.text });
        }
        let executor = connect(server).await?;
        let text = units::read_text(&executor, name, kind).await.map_err(failed)?;
        Ok(Text { text })
    };
    within(READ_TIMEOUT, read).await
}

pub async fn unit_file(server: &Server, name: &UnitName) -> Result<Text, SystemdError> {
    text(server, name, UnitTextKind::File).await
}

pub async fn logs(server: &Server, name: &UnitName) -> Result<Text, SystemdError> {
    text(server, name, UnitTextKind::Log).await
}
