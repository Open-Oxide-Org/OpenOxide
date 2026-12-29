use agent_proto::rpc::ProcessSignal;
use laravel::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
pub enum SignalChoice {
    Term,
    Kill,
}

impl From<SignalChoice> for ProcessSignal {
    fn from(choice: SignalChoice) -> Self {
        match choice {
            SignalChoice::Term => Self::Term,
            SignalChoice::Kill => Self::Kill,
        }
    }
}

/// The process as the page listed it, so a reused pid is not signalled by mistake.
#[laravel::input]
#[validate(authenticated)]
pub struct SignalProcess {
    pub signal: SignalChoice,
    pub name: String,
    pub start_id: u64,
}
