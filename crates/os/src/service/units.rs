//! Unit inventory: typed names and the parsers for `list-units`, `list-unit-files`,
//! multi-unit `show` and `list-timers`.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{ServiceCli, UnitProperty};
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecResult};
use crate::system::usage::parse_proc_uptime;

const SHOW_AT_ONCE: usize = 150;
pub const UNIT_LOG_LINES: &str = "500";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    Service,
    Timer,
}

impl UnitKind {
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Service => ".service",
            Self::Timer => ".timer",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Timer => "timer",
        }
    }
}

/// A service or timer that `systemctl` reads as one unit: no option, glob or path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct UnitName(String);

impl TryFrom<String> for UnitName {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value).ok_or_else(|| "That is not a service or timer name.".into())
    }
}

impl From<UnitName> for String {
    fn from(name: UnitName) -> Self {
        name.0
    }
}

impl UnitName {
    pub fn parse(value: &str) -> Option<Self> {
        let stem = [UnitKind::Service, UnitKind::Timer]
            .iter()
            .find_map(|kind| value.strip_suffix(kind.suffix()))?;
        let allowed = |c: char| c.is_ascii_alphanumeric() || ":_.\\@-".contains(c);
        let valid = value.len() <= 255
            && !stem.is_empty()
            && !stem.starts_with('-')
            // `name@.service` is a template, which cannot be acted on.
            && !stem.ends_with('@')
            && value.chars().all(allowed);
        valid.then(|| Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl IntoCommand for UnitName {
    fn build_str(&self) -> String {
        self.0.clone()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActiveState {
    Active,
    Reloading,
    Inactive,
    Failed,
    Activating,
    Deactivating,
    #[default]
    #[serde(other)]
    Unknown,
}

impl ActiveState {
    fn parse(value: &str) -> Self {
        match value {
            "active" => Self::Active,
            "reloading" => Self::Reloading,
            "inactive" => Self::Inactive,
            "failed" => Self::Failed,
            "activating" => Self::Activating,
            "deactivating" => Self::Deactivating,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnableState {
    Enabled,
    EnabledRuntime,
    Disabled,
    Static,
    Masked,
    Indirect,
    Generated,
    Transient,
    Linked,
    Alias,
    #[default]
    #[serde(other)]
    Unknown,
}

impl EnableState {
    fn parse(value: &str) -> Self {
        match value {
            "enabled" => Self::Enabled,
            "enabled-runtime" => Self::EnabledRuntime,
            "disabled" => Self::Disabled,
            "static" => Self::Static,
            "masked" | "masked-runtime" => Self::Masked,
            "indirect" => Self::Indirect,
            "generated" => Self::Generated,
            "transient" => Self::Transient,
            "linked" | "linked-runtime" => Self::Linked,
            "alias" => Self::Alias,
            _ => Self::Unknown,
        }
    }
}

/// One block of `systemctl show` output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitDetails {
    pub id: String,
    /// The unit's own name and every alias of it.
    pub names: Vec<String>,
    pub description: String,
    pub loaded: bool,
    pub active_state: ActiveState,
    pub sub_state: String,
    pub enable_state: EnableState,
    pub memory_bytes: Option<u64>,
    pub restarts: Option<u32>,
    /// Microseconds after boot at which it last became active.
    pub active_since_usec: Option<u64>,
}

pub const DETAIL_PROPERTIES: [UnitProperty; 11] = [
    UnitProperty::Id,
    UnitProperty::Names,
    UnitProperty::Description,
    UnitProperty::LoadState,
    UnitProperty::ActiveState,
    UnitProperty::SubState,
    UnitProperty::UnitFileState,
    UnitProperty::MemoryCurrent,
    UnitProperty::NRestarts,
    UnitProperty::ActiveEnterTimestampMonotonic,
    UnitProperty::Result,
];

/// Reads `show(DETAIL_PROPERTIES)` of any number of units; blocks are separated by a blank line.
pub fn parse_unit_details(output: &str) -> Vec<UnitDetails> {
    output
        .replace("\r\n", "\n")
        .split("\n\n")
        .filter_map(|block| {
            let values: HashMap<&str, &str> = block.lines().filter_map(|line| line.split_once('=')).collect();
            let value = |property: UnitProperty| values.get(property.name()).copied().unwrap_or_default();
            let id = value(UnitProperty::Id);
            if id.is_empty() {
                return None;
            }
            Some(UnitDetails {
                id: id.to_string(),
                names: value(UnitProperty::Names)
                    .split_whitespace()
                    .map(str::to_string)
                    .collect(),
                description: value(UnitProperty::Description).to_string(),
                loaded: value(UnitProperty::LoadState) != "not-found",
                active_state: ActiveState::parse(value(UnitProperty::ActiveState)),
                sub_state: value(UnitProperty::SubState).to_string(),
                enable_state: EnableState::parse(value(UnitProperty::UnitFileState)),
                // Unset values read as `[not set]` or the largest integer.
                memory_bytes: value(UnitProperty::MemoryCurrent)
                    .parse()
                    .ok()
                    .filter(|bytes| *bytes != u64::MAX),
                restarts: value(UnitProperty::NRestarts).parse().ok(),
                active_since_usec: value(UnitProperty::ActiveEnterTimestampMonotonic)
                    .parse()
                    .ok()
                    .filter(|usec| *usec > 0),
            })
        })
        .collect()
}

/// Unit names of one kind from `list-units` or `list-unit-files` with `--plain --no-legend`.
/// Templates and aliases are left out.
pub fn parse_unit_names(output: &str, kind: UnitKind) -> Vec<UnitName> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().skip_while(|field| *field == "●");
            let name = fields.next()?;
            if fields.next() == Some("alias") || !name.ends_with(kind.suffix()) {
                return None;
            }
            UnitName::parse(name)
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum TimerTime {
    /// Microseconds since the Unix epoch.
    Epoch(u64),
    /// As an older `systemctl` prints it, in the host's time zone.
    Printed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimerEntry {
    pub unit: String,
    pub activates: Option<String>,
    pub next: Option<TimerTime>,
    pub last: Option<TimerTime>,
}

#[derive(Deserialize)]
struct JsonTimer {
    unit: String,
    #[serde(default)]
    activates: Option<String>,
    #[serde(default)]
    next: Option<u64>,
    #[serde(default)]
    last: Option<u64>,
}

/// Reads `list-timers --all --output=json`. Versions that ignore the flag for this command print
/// the table, which is read instead.
pub fn parse_timers(output: &str) -> Vec<TimerEntry> {
    let output = output.trim();
    if output.starts_with('[') {
        let time = |usec: Option<u64>| usec.filter(|usec| *usec > 0 && *usec != u64::MAX).map(TimerTime::Epoch);
        return serde_json::from_str::<Vec<JsonTimer>>(output)
            .unwrap_or_default()
            .into_iter()
            .map(|timer| TimerEntry {
                unit: timer.unit,
                activates: timer.activates.filter(|name| !name.is_empty()),
                next: time(timer.next),
                last: time(timer.last),
            })
            .collect();
    }
    output.lines().filter_map(parse_timer_row).collect()
}

fn parse_timer_row(line: &str) -> Option<TimerEntry> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let unit_at = fields
        .iter()
        .position(|field| field.ends_with(UnitKind::Timer.suffix()))?;
    let is_date = |field: &str| {
        field.len() == 10
            && field.char_indices().all(|(at, c)| {
                if at == 4 || at == 7 {
                    c == '-'
                } else {
                    c.is_ascii_digit()
                }
            })
    };
    let mut times = (0..unit_at)
        .filter(|&at| is_date(fields[at]) && at + 2 < unit_at)
        .map(|at| TimerTime::Printed(fields[at..=at + 2].join(" ")));
    let has_next = !matches!(fields.first(), Some(&("-" | "n/a")));
    let next = if has_next { times.next() } else { None };
    Some(TimerEntry {
        unit: fields[unit_at].to_string(),
        activates: fields.get(unit_at + 1).map(|name| name.to_string()),
        next,
        last: times.next(),
    })
}

/// How much of each unit a read asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitDetail {
    /// Every property of every installed unit, which takes a second or more.
    #[default]
    Full,
    /// Name, state and description of the loaded units, from one quick listing.
    Brief,
}

/// Loaded units as `list-units --all --plain --no-legend` prints them: unit, load, active, sub and
/// description. What only `show` knows is left empty.
pub fn parse_listed_units(output: &str, kind: UnitKind) -> Vec<UnitDetails> {
    output
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().skip_while(|field| *field == "●");
            let name = fields.next()?;
            let (load, active, sub) = (fields.next()?, fields.next()?, fields.next()?);
            if load == "not-found" || !name.ends_with(kind.suffix()) || UnitName::parse(name).is_none() {
                return None;
            }
            Some(UnitDetails {
                id: name.to_string(),
                names: Vec::new(),
                description: fields.collect::<Vec<_>>().join(" "),
                loaded: true,
                active_state: ActiveState::parse(active),
                sub_state: sub.to_string(),
                enable_state: EnableState::Unknown,
                memory_bytes: None,
                restarts: None,
                active_since_usec: None,
            })
        })
        .collect()
}

/// What a unit page reads in one go: the units of one kind, and for timers their schedule.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitInventory {
    pub units: Vec<UnitDetails>,
    pub timers: Vec<TimerEntry>,
    /// Seconds since boot, against which systemd's monotonic timestamps are read.
    pub boot_age: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitVerb {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitTextKind {
    /// The unit file and its drop-ins.
    File,
    /// The last [`UNIT_LOG_LINES`] journal lines.
    Log,
}

/// Loaded units and installed unit files together: a disabled unit is often only the latter.
async fn details(executor: &CommandExecutor, kind: UnitKind) -> ExecResult<Vec<UnitDetails>> {
    let services = ServiceCli { executor };
    let (loaded, files) = tokio::join!(services.list_loaded(kind).run(), services.list_unit_files(kind).run());
    let mut names = BTreeMap::new();
    for output in [loaded?, files?] {
        for name in parse_unit_names(&output.stdout, kind) {
            names.insert(name.as_str().to_string(), name);
        }
    }
    let names: Vec<UnitName> = names.into_values().collect();
    let mut units = BTreeMap::new();
    for chunk in names.chunks(SHOW_AT_ONCE) {
        let output = services.show_units(chunk, &DETAIL_PROPERTIES).run().await?;
        // Keyed by id, as an alias shows the unit it points at.
        for unit in parse_unit_details(&output.stdout) {
            if unit.loaded {
                units.insert(unit.id.clone(), unit);
            }
        }
    }
    Ok(units.into_values().collect())
}

async fn boot_age(executor: &CommandExecutor) -> Option<u64> {
    let output = crate::OsCli::new(executor).system().proc_uptime().run().await.ok()?;
    parse_proc_uptime(&output.stdout)
}

pub async fn read_inventory(
    executor: &CommandExecutor,
    kind: UnitKind,
    detail: UnitDetail,
) -> ExecResult<UnitInventory> {
    let services = ServiceCli { executor };
    let timers = async {
        match kind {
            UnitKind::Timer => ExecResult::Ok(parse_timers(&services.list_timers().run().await?.stdout)),
            UnitKind::Service => Ok(Vec::new()),
        }
    };
    let units = async {
        match detail {
            UnitDetail::Full => details(executor, kind).await,
            UnitDetail::Brief => {
                let listed = services.list_loaded(kind).run().await?;
                Ok(parse_listed_units(&listed.stdout, kind))
            }
        }
    };
    let age = async {
        match detail {
            UnitDetail::Full => boot_age(executor).await,
            UnitDetail::Brief => None,
        }
    };
    let (units, timers, boot_age) = tokio::join!(units, timers, age);
    Ok(UnitInventory {
        units: units?,
        timers: timers?,
        boot_age,
    })
}

/// The names a unit goes by; `None` when systemd has no such unit.
pub async fn lookup(executor: &CommandExecutor, name: &UnitName) -> ExecResult<Option<UnitDetails>> {
    let output = crate::OsCli::new(executor)
        .service(name.as_str())
        .show([UnitProperty::Id, UnitProperty::Names, UnitProperty::LoadState])
        .run()
        .await?;
    Ok(parse_unit_details(&output.stdout).into_iter().find(|unit| unit.loaded))
}

pub async fn act(executor: &CommandExecutor, name: &UnitName, verb: UnitVerb) -> ExecResult<()> {
    let service = crate::OsCli::new(executor).service(name.as_str());
    let command = match verb {
        UnitVerb::Start => service.start(),
        UnitVerb::Stop => service.stop(),
        UnitVerb::Restart => service.restart(),
        UnitVerb::Reload => service.reload(),
        UnitVerb::Enable => service.enable(),
        UnitVerb::Disable => service.disable(),
    };
    command.run().await?;
    Ok(())
}

pub async fn read_text(executor: &CommandExecutor, name: &UnitName, kind: UnitTextKind) -> ExecResult<String> {
    let service = crate::OsCli::new(executor).service(name.as_str());
    let output = match kind {
        UnitTextKind::File => service.cat().run().await?,
        UnitTextKind::Log => service.logs(UNIT_LOG_LINES).run().await?,
    };
    Ok(output.stdout)
}
