//! The WireGuard builders: keys made in process, secrets only on stdin, and the output parsers.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use oxos::OsCli;
use oxos::exec::{AgentCommandRequest, AgentExecutor, AgentTransport, CommandExecutor, ExecResult, ExecStreamEvent};
use oxos::network::{parse_addresses, parse_route_table};
use oxos::wireguard::{WireGuardConfig, WireGuardConfigBuilder, WireGuardKeypair, WireGuardPrivateKey};
use tokio::sync::mpsc;

const PEER_ONE: &str = "nwQHKWewX3F+JSitCr3JSYVfwJg1Gc9kU12xjz5HpmM=";
const PEER_TWO: &str = "K7gNU3sdo+OL0wNhqoVWhr3g6s1xYv72ol/pe/Unols=";

/// Records every command, answers with `stdout`, and fails the program named by `failing`.
#[derive(Debug, Default)]
struct Host {
    stdout: String,
    failing: Option<&'static str>,
    seen: Mutex<Vec<AgentCommandRequest>>,
}

#[async_trait]
impl AgentTransport for Host {
    async fn execute(&self, request: AgentCommandRequest, output: mpsc::Sender<ExecStreamEvent>) -> ExecResult<i32> {
        let code = i32::from(self.failing == Some(request.program.as_str()));
        self.seen.lock().unwrap().push(request);
        let _ = output
            .send(ExecStreamEvent::Stdout(self.stdout.clone().into_bytes()))
            .await;
        Ok(code)
    }
}

impl Host {
    fn executor(self: &Arc<Self>) -> CommandExecutor {
        CommandExecutor::Agent(AgentExecutor::new(self.clone()))
    }

    fn commands(&self) -> Vec<String> {
        let seen = self.seen.lock().unwrap();
        seen.iter()
            .map(|r| format!("{} {}", r.program, r.args.join(" ")))
            .collect()
    }
}

fn config(private_key: WireGuardPrivateKey) -> WireGuardConfig {
    WireGuardConfigBuilder::new(private_key)
        .address("10.210.0.1/24")
        .listen_port(51820)
        .build()
        .unwrap()
}

#[test]
fn generates_a_clamped_pair_that_debug_never_prints() {
    let first = WireGuardKeypair::generate().unwrap();
    let second = WireGuardKeypair::generate().unwrap();
    assert_ne!(first.private_key, second.private_key);
    let bytes = STANDARD.decode(first.private_key.expose()).unwrap();
    assert_eq!(bytes.len(), 32);
    assert_eq!((bytes[0] & 7, bytes[31] & 0b1100_0000), (0, 0b0100_0000));
    assert_eq!(first.private_key.public_key(), Some(first.public_key.clone()));

    for printed in [format!("{first:?}"), format!("{:?}", config(first.private_key.clone()))] {
        assert!(!printed.contains(first.private_key.expose()), "{printed}");
        assert!(printed.contains("redacted"));
    }
}

#[test]
fn derives_the_rfc_7748_public_key() {
    let hex = |text: &str| -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
            .collect()
    };
    let private = hex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
    let public = hex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");

    let derived = WireGuardPrivateKey::from(STANDARD.encode(private)).public_key();

    assert_eq!(derived, Some(STANDARD.encode(public)));
}

#[tokio::test]
async fn a_config_is_written_atomically_owner_only_with_the_key_on_stdin() {
    let host = Arc::new(Host::default());
    let executor = host.executor();
    let keys = WireGuardKeypair::generate().unwrap();
    let secret = keys.private_key.expose().to_string();

    OsCli::new(&executor)
        .wireguard()
        .interface("oxwg0")
        .write_config(&config(keys.private_key))
        .await
        .unwrap();

    let commands = host.commands();
    assert_eq!(commands[0], "mkdir -p /etc/wireguard");
    let staged = commands[1]
        .strip_prefix("install -m 0600 /dev/null ")
        .expect("created private first");
    assert!(staged.starts_with("/etc/wireguard/oxwg0.conf."), "{staged}");
    assert_eq!(commands[2], format!("dd of={staged} status=none"));
    assert_eq!(commands[3], format!("mv -f {staged} /etc/wireguard/oxwg0.conf"));
    assert_eq!(commands.len(), 4, "the running tunnel is left alone: {commands:?}");
    assert!(commands.iter().all(|command| !command.contains(&secret)));
    let seen = host.seen.lock().unwrap();
    assert!(String::from_utf8_lossy(&seen[2].stdin).contains(&secret));
}

#[tokio::test]
async fn a_failed_write_neither_replaces_nor_takes_down_anything() {
    let host = Arc::new(Host {
        failing: Some("dd"),
        ..Default::default()
    });
    let executor = host.executor();
    let keys = WireGuardKeypair::generate().unwrap();
    let secret = keys.private_key.expose().to_string();

    let error = OsCli::new(&executor)
        .wireguard()
        .interface("oxwg0")
        .write_config(&config(keys.private_key))
        .await
        .unwrap_err();

    assert!(!format!("{error:?}").contains(&secret));
    let commands = host.commands();
    assert!(!commands.iter().any(|command| {
        command.starts_with("mv ") || command.starts_with("wg-quick") || command.starts_with("ip ")
    }));
}

#[tokio::test]
async fn backup_and_restore_move_the_file_on_the_host_without_reading_it() {
    let host = Arc::new(Host::default());
    let executor = host.executor();
    let cli = OsCli::new(&executor);
    let interface = cli.wireguard().interface("oxwg0");

    interface.backup_config().await.unwrap();
    let backup = host.commands().join("\n");
    assert!(backup.contains("cp"), "{backup}");
    assert!(backup.contains("/etc/wireguard/oxwg0.conf.prev"), "{backup}");
    assert!(!backup.contains("cat "), "{backup}");

    host.seen.lock().unwrap().clear();
    interface.restore_backup().await.unwrap();
    assert_eq!(
        host.commands(),
        ["mv -f /etc/wireguard/oxwg0.conf.prev /etc/wireguard/oxwg0.conf"]
    );
}

#[tokio::test]
async fn parses_transfer_counters_and_endpoints() {
    let host = Arc::new(Host {
        stdout: format!("{PEER_ONE}\t1024\t2048\n{PEER_TWO}\t0\t0\n"),
        ..Default::default()
    });
    let executor = host.executor();
    let transfers = OsCli::new(&executor)
        .wireguard()
        .interface("oxwg0")
        .transfers()
        .await
        .unwrap();
    assert_eq!((transfers[0].received, transfers[0].sent), (1024, 2048));
    assert_eq!(transfers[1].public_key, PEER_TWO);
    assert_eq!(host.commands(), ["wg show oxwg0 transfer"]);

    let host = Arc::new(Host {
        stdout: format!("{PEER_ONE}\t203.0.113.9:51820\n{PEER_TWO}\t(none)\n"),
        ..Default::default()
    });
    let executor = host.executor();
    let endpoints = OsCli::new(&executor)
        .wireguard()
        .interface("oxwg0")
        .endpoints()
        .await
        .unwrap();
    assert_eq!(endpoints[0].endpoint, Some("203.0.113.9:51820".parse().unwrap()));
    assert_eq!(endpoints[1].endpoint, None);

    for broken in [format!("{PEER_ONE}\t12"), "no-tab".to_string(), "bad\t1\t2".to_string()] {
        let host = Arc::new(Host {
            stdout: broken,
            ..Default::default()
        });
        let executor = host.executor();
        let parsed = OsCli::new(&executor).wireguard().interface("oxwg0").transfers().await;
        assert!(parsed.is_err());
    }
}

#[test]
fn reads_the_subnets_a_host_already_uses() {
    let routes = parse_route_table(
        "default via 10.0.0.1 dev eth0 proto dhcp\n\
         10.0.0.0/24 dev eth0 proto kernel scope link src 10.0.0.5\n\
         172.17.0.0/16 dev docker0 proto kernel scope link src 172.17.0.1 linkdown\n\
         203.0.113.1 dev eth0 scope link\n\
         blackhole 10.99.0.0/16\n\
         10.50.0.0/16\n\
         \tnexthop via 10.0.0.2 dev eth0 weight 1\n",
    );
    let read: Vec<(String, Option<&str>)> = routes
        .iter()
        .map(|route| (route.destination.to_string(), route.interface.as_deref()))
        .collect();
    assert_eq!(
        read,
        [
            ("10.0.0.0/24".to_string(), Some("eth0")),
            ("172.17.0.0/16".to_string(), Some("docker0")),
            ("203.0.113.1/32".to_string(), Some("eth0")),
            ("10.99.0.0/16".to_string(), None),
            ("10.50.0.0/16".to_string(), None),
        ]
    );

    let addresses = parse_addresses(
        "1: lo    inet 127.0.0.1/8 scope host lo\n\
         2: eth0    inet 10.0.0.5/24 brd 10.0.0.255 scope global eth0\n\
         2: eth0    inet6 fe80::1/64 scope link\n",
    );
    assert_eq!(addresses[1].destination.to_string(), "10.0.0.0/24");
    assert_eq!(addresses[1].interface.as_deref(), Some("eth0"));
    assert_eq!(addresses.len(), 3);
}

#[tokio::test]
async fn deletes_a_link_with_typed_arguments() {
    let host = Arc::new(Host::default());
    let executor = host.executor();
    let cli = OsCli::new(&executor);

    let (program, args) = {
        let delete = cli.network().link("oxwg0").delete();
        let (program, args) = delete.command();
        (program, args.join(" "))
    };
    assert_eq!((program, args.as_str()), ("ip", "link delete dev oxwg0"));
    cli.network().link("oxwg0").delete().run().await.unwrap();

    assert_eq!(host.commands(), ["ip link delete dev oxwg0"]);
}
