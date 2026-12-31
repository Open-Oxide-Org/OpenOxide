//! The host's `host_op` line for each task, command and script, joined to the panel's by `call`.

use agent_proto::message::StreamKind;
use agent_proto::trace::{Outcome, TARGET, Transport, program_name, short_id};
use std::time::Instant;

use crate::capabilities::exec::ExecError;

/// Written once the work has ended, so a command refused before it started leaves no line.
pub(crate) struct OpLog {
    transport: Transport,
    op: Op,
    call: String,
    program: Option<String>,
    exit: Option<i32>,
    outcome: Option<Outcome>,
    started: Instant,
}

#[derive(Debug)]
enum Op {
    Call(StreamKind),
    Task(&'static str),
}

impl OpLog {
    pub(crate) fn new(transport: Transport, kind: StreamKind, command_id: &str) -> Self {
        Self::of(transport, Op::Call(kind), command_id)
    }

    pub(crate) fn task(name: &'static str, command_id: &str) -> Self {
        Self::of(Transport::AgentTask, Op::Task(name), command_id)
    }

    fn of(transport: Transport, op: Op, command_id: &str) -> Self {
        Self {
            transport,
            op,
            call: short_id(command_id).to_string(),
            program: None,
            exit: None,
            outcome: None,
            started: Instant::now(),
        }
    }

    pub(crate) fn program(mut self, program: &str) -> Self {
        self.program = program_name(program).map(str::to_string);
        self
    }

    /// The first outcome stands.
    pub(crate) fn settled(&mut self, outcome: Outcome) {
        self.outcome.get_or_insert(outcome);
    }

    pub(crate) fn ended(&mut self, result: &Result<i32, ExecError>) {
        match result {
            Ok(code) => {
                self.exit = (*code != 0).then_some(*code);
                self.settled(Outcome::Ok);
            }
            Err(ExecError::Cancelled) => self.settled(Outcome::Cancelled),
            Err(_) => self.settled(Outcome::Err),
        }
    }

    pub(crate) fn run(mut self, work: impl FnOnce() -> Result<i32, ExecError>) -> Result<i32, ExecError> {
        let result = work();
        self.ended(&result);
        self.write();
        result
    }

    pub(crate) fn write(self) {
        let op = match self.op {
            Op::Call(kind) => format!("{kind:?}"),
            Op::Task(name) => name.to_string(),
        };
        let transport = self.transport.as_str();
        let call = (!self.call.is_empty()).then_some(self.call.as_str());
        let outcome = self.outcome.unwrap_or(Outcome::Err).as_str();
        let ms = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (program, exit) = (self.program.as_deref(), self.exit);
        macro_rules! line {
            ($level:ident) => {
                tracing::$level!(target: TARGET, transport, op, call, ms, outcome, program, exit)
            };
        }
        // Pages poll with commands and scripts, so only a task is worth a line in production.
        match self.op {
            Op::Task(_) => line!(info),
            Op::Call(_) => line!(debug),
        }
    }
}
