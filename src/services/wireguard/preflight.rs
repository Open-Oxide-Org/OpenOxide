//! What a host must look like before it can join. Reads only; nothing on the host changes.

use ipnet::Ipv4Net;
use os::OsCli;
use os::exec::{CommandExecutor, ExecError};
use os::network::{parse_addresses, parse_route_table};
use serde::Serialize;

use crate::services::server::inspection::{self, PortProtocol, parse_listening};
use crate::services::server::packages;
use crate::services::wireguard::plan::{self, INTERFACE};

/// Says the mesh files on a host are this panel's. It holds the server's public key, nothing secret.
pub const MARKER: &str = "/etc/wireguard/oxwg0.openoxide";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode {
    Unsupported,
    ForeignInterface,
    SubnetConflict,
    PortInUse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: ProblemCode,
    pub message: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Preflight {
    pub problems: Vec<Problem>,
    /// A free port, when the asked one is taken.
    pub suggested_port: Option<u16>,
    /// Whether `wireguard-tools` still has to be installed.
    pub installs_tools: bool,
}

impl Preflight {
    pub fn passed(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn summary(&self) -> String {
        self.problems
            .iter()
            .map(|problem| problem.message.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn problem(&mut self, code: ProblemCode, message: impl Into<String>) {
        self.problems.push(Problem {
            code,
            message: message.into(),
        });
    }
}

/// Whether a path exists; a failure to ask is an error, not an absence.
pub async fn exists(executor: &CommandExecutor, path: &str) -> Result<bool, String> {
    match OsCli::new(executor).file(path).exists().run().await {
        Ok(_) => Ok(true),
        Err(ExecError::CommandFailed { .. }) => Ok(false),
        Err(error) => Err(inspection::failure(&error)),
    }
}

/// `Err` means the host could not be asked at all.
pub async fn run(executor: &CommandExecutor, cidr: Ipv4Net, port: u16) -> Result<Preflight, String> {
    let os = OsCli::new(executor);
    let failed = |error: ExecError| inspection::failure(&error);
    let mut report = Preflight::default();

    let routes = os.network().route_table().run().await.map_err(failed)?.stdout;
    let addresses = os.network().addresses().run().await.map_err(failed)?.stdout;
    let links = os.network().interfaces().run().await.map_err(failed)?.stdout;

    if let Err(reason) = packages::support(executor).await {
        report.problem(ProblemCode::Unsupported, reason);
    }
    report.installs_tools = os.has_command("wg").run().await.is_err();

    let ours = exists(executor, MARKER).await?;
    let config = os.wireguard().interface(INTERFACE).config_path();
    let link = links.lines().any(|line| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|name| name.trim_end_matches(':').split('@').next() == Some(INTERFACE))
    });
    if !ours && (link || exists(executor, &config).await?) {
        report.problem(
            ProblemCode::ForeignInterface,
            format!("This host already has a `{INTERFACE}` interface the panel did not create. Remove it first."),
        );
    }

    let mut used = parse_route_table(&routes);
    used.extend(parse_addresses(&addresses));
    if let Some(taken) = plan::conflict(cidr, &used) {
        report.problem(
            ProblemCode::SubnetConflict,
            format!(
                "The mesh subnet {cidr} overlaps {} on {}.",
                taken.destination,
                taken.interface.as_deref().unwrap_or("this host")
            ),
        );
    }

    if !ours {
        let listening = os.network().listen_ports_detailed().run().await.map_err(failed)?.stdout;
        let udp: Vec<u16> = parse_listening(&listening)
            .into_iter()
            .filter(|socket| socket.protocol == PortProtocol::Udp)
            .map(|socket| socket.port)
            .collect();
        if udp.contains(&port) {
            report.suggested_port = (port.saturating_add(1)..=u16::MAX).find(|next| !udp.contains(next));
            report.problem(
                ProblemCode::PortInUse,
                format!("UDP port {port} is already in use on this host."),
            );
        }
    }

    Ok(report)
}
