//! One container of a plan, and the checks on what goes into it.

use std::collections::BTreeMap;

use os::docker::core::types::ImageRef;
use os::docker::core::{Cpu, Memory};

use super::SwarmPlan;
use crate::models::Service;
use crate::services::agent::types::TRAEFIK_NETWORK;
use crate::services::deploy::options::RuntimeOptions;

pub fn container_name(service_id: u64) -> String {
    format!("openoxide-svc-{service_id}")
}

#[derive(Clone, Debug)]
pub struct ContainerPlan {
    pub name: String,
    pub service_id: u64,
    pub image: String,
    pub env: BTreeMap<String, String>,
    /// `None` binds no host port; the container is only reachable over its Docker networks.
    pub publish: Option<Publish>,
    /// The proxy network, for containers domains can route to.
    pub network: Option<&'static str>,
    /// Host directory and the path it is mounted at.
    pub mount: Option<(String, String)>,
    pub entrypoint: Option<&'static str>,
    pub command: Vec<String>,
    pub memory: Option<Memory>,
    pub cpus: Option<Cpu>,
    pub options: RuntimeOptions,
    /// Set for services whose `deploy_mode` is `swarm`; standalone plans never carry one.
    pub swarm: Option<SwarmPlan>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publish {
    /// `None` listens on every interface.
    pub host_ip: Option<&'static str>,
    pub host: u16,
    pub container: u16,
}

/// An application's container: behind the proxy, with its host port on loopback only.
pub(super) fn web_container(
    service: &Service,
    image: String,
    env: BTreeMap<String, String>,
    container_port: u16,
    entrypoint: Option<&'static str>,
    command: Vec<String>,
) -> Result<Box<ContainerPlan>, String> {
    let port = port_number(service.port)?;
    Ok(Box::new(ContainerPlan {
        image,
        name: container_name(service.id),
        service_id: service.id,
        env,
        publish: Some(Publish {
            host_ip: Some("127.0.0.1"),
            host: port,
            container: container_port,
        }),
        network: Some(TRAEFIK_NETWORK),
        mount: None,
        entrypoint,
        command,
        memory: memory_limit(service.memory_limit.as_deref())?,
        cpus: cpu_limit(service.cpu_limit.as_deref())?,
        options: RuntimeOptions::default(),
        swarm: None,
    }))
}

pub(super) fn port_number(port: i32) -> Result<u16, String> {
    u16::try_from(port)
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(|| "Invalid service port".to_string())
}

/// Reads Docker's `--memory` spelling: `512m`, `1g`, `1.5GB` or plain bytes.
pub fn memory_limit(limit: Option<&str>) -> Result<Option<Memory>, String> {
    let Some(limit) = limit.map(str::trim).filter(|limit| !limit.is_empty()) else {
        return Ok(None);
    };
    limit
        .parse()
        .map(Some)
        .map_err(|_| format!("Invalid memory limit \"{limit}\". Use a value such as 512m or 1g."))
}

pub(super) fn cpu_limit(limit: Option<&str>) -> Result<Option<Cpu>, String> {
    let Some(limit) = limit.map(str::trim).filter(|limit| !limit.is_empty()) else {
        return Ok(None);
    };
    limit
        .parse()
        .map(Some)
        .map_err(|_| format!("Invalid CPU limit \"{limit}\". Use a number of cores such as 0.5 or 2."))
}

pub(super) fn check_image(image: &str) -> Result<(), String> {
    image
        .parse::<ImageRef>()
        .map(drop)
        .map_err(|error| format!("Invalid Docker image reference: {error}."))
}

/// Splits a start command into the arguments Docker passes to the container. No shell reads it, so
/// shell syntax is refused rather than passed through as literal text.
pub(super) fn command_words(command: &str) -> Result<Vec<String>, String> {
    let words = shlex::split(command).ok_or("Start command has an unclosed quote.")?;
    if words
        .iter()
        .any(|word| matches!(word.as_str(), "&&" | "||" | "|" | ";" | "&" | ">" | ">>" | "<"))
    {
        return Err("Start command is not run by a shell. Put chained commands in a script.".to_string());
    }
    Ok(words)
}
