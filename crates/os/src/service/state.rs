//! `systemctl show` and `reset-failed`, for following a unit to its end.

use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecOutput, ExecResult};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitProperty {
    LoadState,
    ActiveState,
    SubState,
    Result,
    ExecMainStatus,
    Id,
    Names,
    Description,
    UnitFileState,
    MemoryCurrent,
    NRestarts,
    ActiveEnterTimestampMonotonic,
}

impl UnitProperty {
    pub const fn name(self) -> &'static str {
        match self {
            Self::LoadState => "LoadState",
            Self::ActiveState => "ActiveState",
            Self::SubState => "SubState",
            Self::Result => "Result",
            Self::ExecMainStatus => "ExecMainStatus",
            Self::Id => "Id",
            Self::Names => "Names",
            Self::Description => "Description",
            Self::UnitFileState => "UnitFileState",
            Self::MemoryCurrent => "MemoryCurrent",
            Self::NRestarts => "NRestarts",
            Self::ActiveEnterTimestampMonotonic => "ActiveEnterTimestampMonotonic",
        }
    }
}

/// What a unit is doing, read from `show` output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitState {
    /// systemd knows no unit of this name.
    Missing,
    Running,
    Finished {
        exit_code: i32,
        success: bool,
    },
}

pub const RUN_STATE: [UnitProperty; 5] = [
    UnitProperty::LoadState,
    UnitProperty::ActiveState,
    UnitProperty::SubState,
    UnitProperty::Result,
    UnitProperty::ExecMainStatus,
];

/// Reads the output of `show(RUN_STATE)` for a unit started with `remain_after_exit`.
pub fn parse_unit_state(output: &str) -> UnitState {
    let value = |property: UnitProperty| {
        output
            .lines()
            .find_map(|line| line.trim().strip_prefix(property.name())?.strip_prefix('='))
            .unwrap_or_default()
    };
    if value(UnitProperty::LoadState) == "not-found" {
        return UnitState::Missing;
    }
    let ended =
        value(UnitProperty::SubState) == "exited" || matches!(value(UnitProperty::ActiveState), "failed" | "inactive");
    if !ended {
        return UnitState::Running;
    }
    UnitState::Finished {
        exit_code: value(UnitProperty::ExecMainStatus).parse().unwrap_or(-1),
        success: value(UnitProperty::Result) == "success",
    }
}

pub struct ServiceShowBuilder<'a> {
    executor: &'a CommandExecutor,
    args: Vec<String>,
}

impl<'a> ServiceShowBuilder<'a> {
    pub(crate) fn show(executor: &'a CommandExecutor, name: String, properties: &[UnitProperty]) -> Self {
        let names: Vec<&str> = properties.iter().map(|property| property.name()).collect();
        Self {
            executor,
            args: vec!["show".into(), format!("--property={}", names.join(",")), name],
        }
    }

    pub(crate) fn show_units(
        executor: &'a CommandExecutor,
        names: &[super::UnitName],
        properties: &[UnitProperty],
    ) -> Self {
        let properties: Vec<&str> = properties.iter().map(|property| property.name()).collect();
        let mut args = vec!["show".into(), format!("--property={}", properties.join(","))];
        args.extend(names.iter().map(|name| name.as_str().to_string()));
        Self { executor, args }
    }

    pub(crate) fn reset_failed(executor: &'a CommandExecutor, name: String) -> Self {
        Self {
            executor,
            args: vec!["reset-failed".into(), name],
        }
    }

    pub async fn run(self) -> ExecResult<ExecOutput> {
        self.executor.run("systemctl", &self.args).await
    }
}

impl IntoCommand for ServiceShowBuilder<'_> {
    fn build_str(&self) -> String {
        std::iter::once("systemctl".to_string())
            .chain(self.args.iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}
