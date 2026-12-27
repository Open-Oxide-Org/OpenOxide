//! The one reading of a CLI argument list for Engine API mode. A flag that is not listed for its
//! command is an error, so nothing is ever dropped or mistaken for a resource name.

use crate::docker::{DockerError, DockerResult};

/// What a command accepts. Aliases are joined with `|`, the first being the name to look up.
struct Spec {
    switches: &'static [&'static str],
    values: &'static [&'static str],
    positionals: usize,
    /// Everything after the first `positionals` words belongs to the program being run.
    trailing: bool,
}

const fn spec(switches: &'static [&'static str], values: &'static [&'static str], positionals: usize) -> Spec {
    Spec {
        switches,
        values,
        positionals,
        trailing: false,
    }
}

const MANY: usize = usize::MAX;
const LIST: &[&str] = &["--filter|-f", "--format"];

const CONTAINER_CREATE: &[&str] = &[
    "--name",
    "--hostname",
    "--workdir|-w",
    "--user|-u",
    "--entrypoint",
    "--env|-e",
    "--env-file",
    "--platform",
    "--label|-l",
    "--publish|-p",
    "--volume|-v",
    "--mount",
    "--cap-add",
    "--cap-drop",
    "--dns",
    "--security-opt",
    "--device",
    "--add-host",
    "--shm-size",
    "--restart",
    "--network-alias",
    "--network",
    "--memory|-m",
    "--memory-reservation",
    "--cpus",
    "--pid",
    "--stop-timeout",
    "--log-driver",
    "--health-cmd",
    "--health-interval",
    "--health-timeout",
    "--health-retries",
    "--sysctl",
];

const SERVICE_UPDATE: &[&str] = &[
    "--image",
    "--replicas",
    "--env-add",
    "--env-rm",
    "--label-add",
    "--label-rm",
    "--limit-memory",
    "--update-parallelism",
    "--update-delay",
];

fn command_spec(command: &str, action: Option<&str>) -> Option<Spec> {
    Some(match (command, action.unwrap_or_default()) {
        ("container", "ls" | "ps") => spec(&["--all|-a", "--no-trunc", "--quiet|-q"], LIST, 0),
        ("image", "ls") => spec(&["--all|-a", "--no-trunc", "--quiet|-q"], LIST, 0),
        ("images", _) => spec(&["--all|-a", "--no-trunc", "--quiet|-q"], LIST, 0),
        ("volume" | "network" | "secret" | "config" | "service" | "node", "ls") => {
            spec(&["--no-trunc", "--quiet|-q"], LIST, 0)
        }
        ("service" | "node", "ps") => spec(&["--no-trunc", "--quiet|-q"], LIST, 1),
        ("volume", "create") => spec(&[], &["--driver|-d", "--label", "--opt|-o"], 1),
        ("network", "create") => spec(
            &["--attachable", "--internal", "--ipv6"],
            &["--driver|-d", "--subnet", "--gateway", "--label", "--opt|-o", "--scope"],
            1,
        ),
        ("image", "pull") => spec(&["--all-tags|-a"], &["--platform"], 1),
        ("image", "push") => spec(&[], &[], 1),
        ("image", "rm" | "remove") => spec(&["--force|-f"], &[], 1),
        ("image" | "volume" | "network" | "secret" | "config" | "node", "inspect") => spec(&[], &[], 1),
        ("container" | "service", "inspect") => spec(&[], &[], 1),
        ("image", "history") => spec(&[], &[], 1),
        ("image", "tag") => spec(&[], &[], 2),
        ("service", "create") => spec(&["--detach|-d"], &["--name", "--replicas", "--env|-e"], 1),
        ("service", "update") => spec(&["--force", "--detach|-d", "--with-registry-auth"], SERVICE_UPDATE, 1),
        ("service", "scale") => spec(&["--detach|-d"], &[], MANY),
        ("service", "rollback") => spec(&["--detach|-d"], &[], 1),
        ("service", "logs") => spec(&["--follow|-f", "--timestamps|-t"], &["--tail|-n", "--since"], 1),
        ("service" | "volume" | "network" | "secret" | "config", "rm" | "remove") => spec(&[], &[], 1),
        ("node", "rm" | "remove") => spec(&["--force|-f"], &[], 1),
        ("node", "promote" | "demote") => spec(&[], &[], 1),
        ("node", "update") => spec(&[], &["--availability", "--role", "--label-add", "--label-rm"], 1),
        ("swarm", "init") => spec(
            &["--force-new-cluster"],
            &[
                "--advertise-addr",
                "--listen-addr",
                "--data-path-port",
                "--default-addr-pool",
                "--default-addr-pool-mask-length",
            ],
            0,
        ),
        ("swarm", "join") => spec(
            &[],
            &["--token", "--advertise-addr", "--listen-addr", "--data-path-port"],
            1,
        ),
        ("swarm", "leave") => spec(&["--force|-f"], &[], 0),
        ("swarm", "unlock") => spec(&[], &[], 1),
        ("swarm" | "system", "inspect" | "df" | "info") => spec(&[], &["--format"], 0),
        ("info" | "version", _) => spec(&[], &["--format"], 0),
        ("system", "events") => spec(&[], &["--since", "--until", "--filter|-f"], 0),
        ("login", _) | ("system", "login") => spec(&[], &["--username|-u", "--password|-p"], 1),
        ("container", "start" | "pause" | "unpause" | "wait" | "top" | "port") => spec(&[], &[], 1),
        ("container", "stop" | "restart" | "kill") => spec(&[], &[], 1),
        ("container", "rm" | "remove") => spec(&["--force|-f", "--volumes|-v", "--link|-l"], &[], 1),
        ("container", "logs") => spec(
            &["--follow|-f", "--timestamps|-t"],
            &["--tail|-n", "--since", "--until"],
            1,
        ),
        ("container", "stats") => spec(&["--no-stream", "--no-trunc"], &["--format"], MANY),
        ("container", "rename") => spec(&[], &[], 2),
        ("container", "update") => spec(&[], &["--memory|-m", "--cpus", "--restart"], 1),
        ("network", "connect" | "disconnect") => spec(&[], &[], 2),
        ("container" | "network", "prune") => spec(&["--force|-f"], &["--filter"], 0),
        ("image" | "volume", "prune") => spec(&["--force|-f", "--all|-a"], &["--filter"], 0),
        ("container", "create" | "run") => Spec {
            switches: &[
                "--init",
                "--rm",
                "--privileged",
                "--tty|-t",
                "--interactive|-i",
                "--detach|-d",
            ],
            values: CONTAINER_CREATE,
            positionals: 1,
            trailing: true,
        },
        ("container", "exec") => Spec {
            switches: &["--tty|-t", "--interactive|-i", "--detach|-d"],
            values: &["--user|-u", "--workdir|-w", "--env|-e"],
            positionals: 1,
            trailing: true,
        },
        ("image", "build") => spec(
            &["--no-cache", "--pull"],
            &[
                "--tag|-t",
                "--file|-f",
                "--target",
                "--platform",
                "--build-arg",
                "--label",
                "--cache-from",
                "--progress",
            ],
            1,
        ),
        _ => return None,
    })
}

/// Commands that are a single word, so the second argument already is a flag or a positional.
fn words(command: &str) -> usize {
    match command {
        "info" | "version" | "login" | "images" => 1,
        _ => 2,
    }
}

#[derive(Debug, Default)]
pub struct ApiArgs {
    flags: Vec<(&'static str, String)>,
    positionals: Vec<String>,
    trailing: Vec<String>,
}

impl ApiArgs {
    pub fn parse(args: &[String]) -> DockerResult<Self> {
        let command = args.first().map(String::as_str).unwrap_or_default();
        let skip = words(command);
        let action = (skip == 2).then(|| args.get(1).map(String::as_str)).flatten();
        let spec = command_spec(command, action)
            .ok_or_else(|| error(format!("no Docker Engine API mapping for: docker {}", args.join(" "))))?;
        let name = args[..skip.min(args.len())].join(" ");
        let unsupported = |flag: &str| {
            error(format!(
                "Docker Engine API mode does not support `{flag}` for docker {name}"
            ))
        };

        let mut parsed = Self::default();
        let mut rest = args.iter().skip(skip);
        while let Some(arg) = rest.next() {
            if spec.trailing && parsed.positionals.len() == spec.positionals {
                parsed.trailing.push(arg.clone());
                parsed.trailing.extend(rest.cloned());
                break;
            }
            if arg.len() > 1 && arg.starts_with('-') {
                let (flag, inline) = match arg.split_once('=') {
                    Some((flag, value)) => (flag, Some(value)),
                    None => (arg.as_str(), None),
                };
                if let Some(canonical) = find(spec.values, flag) {
                    let value = match inline {
                        Some(value) => value.to_owned(),
                        None => rest
                            .next()
                            .cloned()
                            .ok_or_else(|| error(format!("flag {flag} needs a value")))?,
                    };
                    parsed.flags.push((canonical, value));
                } else if let Some(canonical) = find(spec.switches, flag) {
                    match inline {
                        None | Some("true") => parsed.flags.push((canonical, String::new())),
                        Some("false") => {}
                        Some(_) => return Err(unsupported(arg)),
                    }
                } else {
                    return Err(unsupported(flag));
                }
            } else if parsed.positionals.len() < spec.positionals {
                parsed.positionals.push(arg.clone());
            } else {
                return Err(unsupported(arg));
            }
        }
        Ok(parsed)
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|(name, _)| *name == flag)
    }

    /// The last occurrence wins, as it does for the CLI.
    pub fn value(&self, flag: &str) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|(name, _)| *name == flag)
            .map(|(_, value)| value.as_str())
    }

    pub fn values<'a>(&'a self, flag: &'a str) -> impl Iterator<Item = &'a str> {
        self.flags
            .iter()
            .filter(move |(name, _)| *name == flag)
            .map(|(_, value)| value.as_str())
    }

    /// Every flag in the order given.
    pub fn flags(&self) -> impl Iterator<Item = (&'static str, &str)> {
        self.flags.iter().map(|(name, value)| (*name, value.as_str()))
    }

    pub fn positionals(&self) -> &[String] {
        &self.positionals
    }

    pub fn trailing(&self) -> &[String] {
        &self.trailing
    }

    pub fn positional(&self, index: usize) -> DockerResult<&str> {
        self.positionals
            .get(index)
            .map(String::as_str)
            .ok_or_else(|| error("a resource identifier is required"))
    }
}

fn find(list: &'static [&'static str], flag: &str) -> Option<&'static str> {
    list.iter()
        .find(|names| names.split('|').any(|name| name == flag))
        .map(|names| names.split('|').next().unwrap_or(names))
}

fn error(message: impl Into<String>) -> DockerError {
    DockerError::Docker(message.into())
}
