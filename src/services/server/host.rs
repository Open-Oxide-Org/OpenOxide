//! The tasks of a host, by domain.
//!
//! ```ignore
//! Host::over(Some(&link), executor).firewall().confirm().await?;
//! Host::on(&server).server().cleanup(targets, proxy_container).on_event(|event| ..).await?;
//! ```
//!
//! The methods are declared in `host_tasks`, one `#[host_service]` block per domain. Each only
//! builds its request; awaiting the [`Call`] runs it.

use host_tasks::Handler;
use host_tasks::client::{Caller, Client};
use os::exec::CommandExecutor;

use crate::models::Server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::tasks::{Call, HostCall, Target};

pub struct Host;

impl Host {
    /// See [`HostCall::on`].
    pub fn on(server: &Server) -> Client<Target<'_>> {
        Client(Target::Server(server))
    }

    /// See [`HostCall::over`].
    pub fn over<'a>(link: Option<&'a ServerExecutor>, commands: &'a CommandExecutor) -> Client<Target<'a>> {
        Client(Target::Over { link, commands })
    }
}

impl<'a> Caller for Target<'a> {
    type Call<T: Handler> = Call<'a, T>;

    fn call<T: Handler>(self, task: T) -> Call<'a, T> {
        HostCall::call(task, self)
    }
}
