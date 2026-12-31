//! Who holds each listening port: the user of its process, and for a port Docker publishes, the
//! container or Swarm service behind it. Every lookup is best effort; the ports show without it.

use agent_proto::message::StreamKind;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use os::OsCli;
use os::docker::{DockerCli, ServiceSummary};
use os::exec::CommandExecutor;
use os::network::listening::parse_users;

use crate::http::dto::docker::{DockerContainer, DockerOwner};
use crate::models::Server;
use crate::services::server::docker::containers;
use crate::services::server::docker::ownership::{Facts, Ownership};
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::{ListeningPort, PortContainer, PortProtocol, PortService};

const DOCKER_TIMEOUT: Duration = Duration::from_secs(30);
const SOCKETS_TIMEOUT: Duration = Duration::from_secs(20);
/// Listens for published ports when Docker runs its userland proxy.
const DOCKER_PROXY: &str = "docker-proxy";
/// Listens for Swarm ingress ports, and for published ones without the proxy.
const DOCKER_DAEMON: &str = "dockerd";

/// What Docker says holds ports: its containers and, on a manager, its Swarm services.
pub struct DockerHolders {
    containers: Vec<DockerContainer>,
    services: Vec<(ServiceSummary, DockerOwner)>,
}

pub async fn docker_holders(server: &Server) -> DockerHolders {
    let mut holders = DockerHolders {
        containers: Vec::new(),
        services: Vec::new(),
    };
    let Ok(transport) = ServerExecutor::new(server) else {
        return holders;
    };
    let docker = transport.docker(DOCKER_TIMEOUT);
    let (containers, services) = tokio::join!(containers::list(server, &docker), async {
        match server.swarm_state.as_deref() {
            Some("active") => swarm_services(server, &docker).await,
            _ => Vec::new(),
        }
    });
    match containers {
        Ok(containers) => holders.containers = containers,
        Err(error) => tracing::debug!(%error, server = server.id, "Could not list containers for port owners"),
    }
    holders.services = services;
    holders
}

/// `prefetched` are holders already asked for; `None` asks only when a socket may be Docker's.
pub async fn resolve_owners(
    server: &Server,
    executor: &CommandExecutor,
    sockets: &mut [ListeningPort],
    prefetched: Option<DockerHolders>,
) {
    resolve_users(executor, sockets).await;

    // Without root `ss` names nobody, so an unnamed socket may still be Docker's.
    if !sockets.iter().any(may_be_docker) {
        return;
    }
    let holders = match prefetched {
        Some(holders) => holders,
        None => docker_holders(server).await,
    };
    assign_containers(sockets, &holders.containers);
    assign_swarm_services(sockets, &holders.services);
}

/// The listening sockets as the host reads them itself, users included.
pub async fn typed_sockets(server: &Server) -> Option<Vec<ListeningPort>> {
    let executor = ServerExecutor::new(server).ok()?;
    let call = executor.typed(StreamKind::ListListeningSockets, async |client| {
        client.list_listening_sockets().await
    });
    let reply = tokio::time::timeout(SOCKETS_TIMEOUT, call).await.ok()??;
    match reply {
        Ok(list) => Some(list.sockets.into_iter().map(ListeningPort::from).collect()),
        Err(error) => {
            tracing::debug!(%error, server = server.id, "The host could not list its sockets");
            None
        }
    }
}

/// Only sockets the host did not already put a user to.
async fn resolve_users(executor: &CommandExecutor, sockets: &mut [ListeningPort]) {
    let unnamed = sockets.iter().filter(|socket| socket.user.is_none());
    let mut pids: Vec<u32> = unnamed.filter_map(|socket| socket.pid).collect();
    pids.sort_unstable();
    pids.dedup();
    if pids.is_empty() {
        return;
    }
    // A process that has exited fails the whole `ps` on some hosts; the ports still show.
    let Ok(output) = OsCli::new(executor).network().process_users(&pids).run().await else {
        return;
    };
    let users = parse_users(&output.stdout);
    for socket in sockets.iter_mut().filter(|socket| socket.user.is_none()) {
        socket.user = socket.pid.and_then(|pid| users.get(&pid).cloned());
    }
}

fn may_be_docker(socket: &ListeningPort) -> bool {
    matches!(socket.process.as_deref(), None | Some(DOCKER_PROXY | DOCKER_DAEMON))
}

/// A publication as Docker writes it, `0.0.0.0:8080->80/tcp` or `[::]:8080->80/tcp`.
fn publication(text: &str) -> Option<(&str, u16, PortProtocol)> {
    let (host, target) = text.split_once("->")?;
    let (address, port) = host.rsplit_once(':')?;
    let protocol = match target.rsplit_once('/')?.1 {
        "tcp" => PortProtocol::Tcp,
        "udp" => PortProtocol::Udp,
        _ => return None,
    };
    Some((address.trim_matches(['[', ']']), port.parse().ok()?, protocol))
}

/// Matches on address, port and protocol, so another process on the same port number is not
/// mistaken for a container.
pub fn assign_containers(sockets: &mut [ListeningPort], containers: &[DockerContainer]) {
    let published: HashMap<(&str, u16, PortProtocol), &DockerContainer> = containers
        .iter()
        .flat_map(|container| {
            let ports = container.ports.iter().filter_map(|port| publication(port));
            ports.map(move |key| (key, container))
        })
        .collect();

    for socket in sockets.iter_mut().filter(|socket| may_be_docker(socket)) {
        // `ss` writes a dual-stack socket as `*`.
        let addresses: &[&str] = match socket.address.as_str() {
            "*" => &["*", "0.0.0.0", "::"],
            _ => &[socket.address.as_str()],
        };
        let found = addresses
            .iter()
            .find_map(|address| published.get(&(*address, socket.port, socket.protocol)));
        if let Some(container) = found {
            socket.container = Some(PortContainer {
                name: Some(container.item.name.clone()),
                service: panel_service(&container.item.owner),
            });
        }
    }
}

fn panel_service(owner: &DockerOwner) -> Option<PortService> {
    match owner {
        DockerOwner::Service { id, name } => Some(PortService {
            id: *id,
            name: name.clone(),
        }),
        _ => None,
    }
}

/// The host ports in a `docker service ls` column such as `*:8080->80/tcp, *:9000-9002->9000-9002/udp`.
pub fn ingress_ports(column: &str) -> HashSet<(u16, PortProtocol)> {
    column
        .split(',')
        .filter_map(|entry| {
            let (host, target) = entry.trim().split_once("->")?;
            let ports = host.rsplit_once(':')?.1;
            let protocol = match target.rsplit_once('/')?.1 {
                "tcp" => PortProtocol::Tcp,
                "udp" => PortProtocol::Udp,
                _ => return None,
            };
            let (first, last) = ports.split_once('-').unwrap_or((ports, ports));
            Some((first.parse::<u16>().ok()?..=last.parse().ok()?).map(move |port| (port, protocol)))
        })
        .flatten()
        .collect()
}

/// Only a manager answers this.
async fn swarm_services(server: &Server, docker: &DockerCli) -> Vec<(ServiceSummary, DockerOwner)> {
    let Ok(services) = docker.services().list().run_json().await else {
        return Vec::new();
    };
    let facts: Vec<Facts> = services
        .iter()
        .map(|service| Facts {
            name: service.name.clone(),
            ..Facts::default()
        })
        .collect();
    let Ok(ownership) = Ownership::load(server, &facts).await else {
        return Vec::new();
    };
    services
        .into_iter()
        .zip(&facts)
        .map(|(service, facts)| (service, ownership.owner(facts)))
        .collect()
}

/// Ingress ports belong to a Swarm service rather than to any one container.
fn assign_swarm_services(sockets: &mut [ListeningPort], services: &[(ServiceSummary, DockerOwner)]) {
    for (service, owner) in services {
        let ports = ingress_ports(&service.ports);
        for socket in sockets.iter_mut() {
            if socket.container.is_none() && may_be_docker(socket) && ports.contains(&(socket.port, socket.protocol)) {
                socket.container = Some(PortContainer {
                    name: Some(service.name.clone()),
                    service: panel_service(owner),
                });
            }
        }
    }
}
