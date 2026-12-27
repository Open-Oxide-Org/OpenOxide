use laravel::http::StatusCode;

use crate::services::fail2ban::control::Refused;
use crate::services::fail2ban::guard::{Refusal, Warning};

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateFail2ban {
    pub running: bool,
}

#[laravel::input]
#[validate(authenticated)]
pub struct StoreFail2banBan {
    #[validate(required, max_length(64))]
    pub ip: String,
    /// Confirms a ban the panel warned about.
    #[serde(default)]
    pub acknowledged: bool,
}

/// The status and error code each refusal answers with.
pub fn refusal_code(refused: &Refused) -> (StatusCode, &'static str) {
    let code = match refused {
        Refused::Busy => "server_busy",
        Refused::Unavailable(_) => "fail2ban_unavailable",
        Refused::NotRunning => "fail2ban_not_running",
        Refused::UnknownJail(_) => return (StatusCode::NOT_FOUND, "unknown_jail"),
        Refused::Guard(_, Refusal::NotRoutable) => "bans_not_routable",
        Refused::Guard(_, Refusal::Panel) => "bans_panel",
        Refused::Guard(_, Refusal::Server) => "bans_server",
        Refused::Guard(_, Refusal::You) => "bans_you",
        Refused::Unconfirmed(_, Warning::KnownServer) => "bans_known_server",
        Refused::Unconfirmed(_, Warning::ConnectedSsh) => "bans_connected_ssh",
        Refused::NoPanelAddress => "no_panel_address",
        Refused::NoJails => "no_jails",
        Refused::BadConfig(_) => "bad_config",
    };
    (StatusCode::CONFLICT, code)
}
