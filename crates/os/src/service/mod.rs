use crate::exec::CommandExecutor;
use crate::exec::script::IntoCommand;

pub mod action;
pub mod builder;
pub mod list;
pub mod logs;
pub mod state;
pub mod transient;
pub mod units;

pub use action::ServiceActionBuilder;
pub use builder::ServiceBuilder;
pub use list::ServiceCommandBuilder;
pub use logs::ServiceLogsBuilder;
pub use state::{RUN_STATE, ServiceShowBuilder, UnitProperty, UnitState, parse_unit_state};
pub use transient::TransientUnitBuilder;
pub use units::{
    ActiveState, DETAIL_PROPERTIES, EnableState, TimerEntry, TimerTime, UNIT_LOG_LINES, UnitDetail, UnitDetails,
    UnitInventory, UnitKind, UnitName, UnitTextKind, UnitVerb, parse_listed_units, parse_timers, parse_unit_details,
    parse_unit_names,
};

pub struct ServiceCli<'a> {
    pub(crate) executor: &'a CommandExecutor,
}

impl<'a> ServiceCli<'a> {
    pub fn list(&self) -> ServiceCommandBuilder<'a> {
        ServiceCommandBuilder::new(
            self.executor,
            vec!["list-units".to_string(), "--type=service".to_string()],
        )
    }
    pub fn list_running(&self) -> ServiceCommandBuilder<'a> {
        ServiceCommandBuilder::new(
            self.executor,
            vec![
                "list-units".to_string(),
                "--type=service".to_string(),
                "--state=running".to_string(),
            ],
        )
    }
    pub fn list_failed(&self) -> ServiceCommandBuilder<'a> {
        ServiceCommandBuilder::new(
            self.executor,
            vec![
                "list-units".to_string(),
                "--type=service".to_string(),
                "--state=failed".to_string(),
            ],
        )
    }
    /// Every loaded unit of `kind`, inactive ones included.
    pub fn list_loaded(&self, kind: UnitKind) -> ServiceCommandBuilder<'a> {
        self.plain(["list-units", "--all"], Some(kind))
    }
    /// Every installed unit file of `kind`, loaded or not.
    pub fn list_unit_files(&self, kind: UnitKind) -> ServiceCommandBuilder<'a> {
        self.plain(["list-unit-files"], Some(kind))
    }
    pub fn list_timers(&self) -> ServiceCommandBuilder<'a> {
        self.plain(["list-timers", "--all", "--output=json"], None)
    }
    pub fn show_units(&self, names: &[UnitName], properties: &[UnitProperty]) -> ServiceShowBuilder<'a> {
        ServiceShowBuilder::show_units(self.executor, names, properties)
    }
    fn plain<const N: usize>(&self, verb: [&str; N], kind: Option<UnitKind>) -> ServiceCommandBuilder<'a> {
        let mut args: Vec<String> = verb.iter().map(|arg| arg.to_string()).collect();
        args.extend(kind.map(|kind| format!("--type={}", kind.name())));
        args.extend(["--plain", "--no-legend", "--no-pager"].map(str::to_string));
        ServiceCommandBuilder::new(self.executor, args)
    }
    pub fn daemon_reload(&self) -> ServiceCommandBuilder<'a> {
        ServiceCommandBuilder::new(self.executor, vec!["daemon-reload".to_string()])
    }
    pub fn transient(&self, unit: impl IntoCommand, program: impl IntoCommand) -> TransientUnitBuilder<'a> {
        TransientUnitBuilder::new(self.executor, unit, program)
    }
    pub fn service(&self, name: impl IntoCommand) -> ServiceBuilder<'a> {
        ServiceBuilder::new(self.executor, name)
    }
}
