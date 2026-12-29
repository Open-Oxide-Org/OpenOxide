//! Memory and latency of one panel and one host, each in its own process, on loopback.
//! `cargo run -p agent_proto --example loopback_rss --profile agent [-- relay]`; `relay` also
//! connects both sides to the public relays.

use std::io::{BufRead, BufReader};
use std::net::{Ipv4Addr, SocketAddr};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use agent_proto::codec::{FrameKind, MAX_DATA_CHUNK, read_frame, write_frame};
use agent_proto::message::{Capability, HostHello};
use agent_proto::transport::{HostDialer, Network, PanelListener, RelayChoice};
use agent_proto::{EndpointAddr, PROTOCOL_VERSION, SecretKey};

const TRANSFER: usize = 256 << 20;

fn report(side: &str, stage: &str) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| -> f64 {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|value| value.split_whitespace().next()?.parse().ok())
            .map_or(0.0, |kib: f64| kib / 1024.0)
    };
    eprintln!(
        "{side:5} {stage:28} rss {:6.1} MiB   anon {:6.1} MiB   peak {:6.1} MiB",
        field("VmRSS:"),
        field("RssAnon:"),
        field("VmHWM:")
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("host") => host(&args[1], network(args.get(2).map(String::as_str))).await,
        mode => panel(mode).await,
    }
}

fn network(mode: Option<&str>) -> Network {
    if mode == Some("relay") {
        return Network::default();
    }
    Network {
        relay: RelayChoice::Disabled,
        bind: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
    }
}

async fn panel(mode: Option<&str>) {
    report("panel", "process start");
    let network = network(mode);
    let panel = PanelListener::bind(SecretKey::generate(), &network).await.unwrap();
    if network.relay == RelayChoice::Default {
        let online = tokio::time::timeout(Duration::from_secs(20), panel.endpoint().online()).await;
        eprintln!("panel relay connected: {}", online.is_ok());
    }
    report("panel", "endpoint bound");

    let port = panel.endpoint().bound_sockets()[0].port();
    let address = EndpointAddr::new(panel.endpoint().id()).with_ip_addr((Ipv4Addr::LOCALHOST, port).into());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("host")
        .arg(serde_json::to_string(&address).unwrap())
        .args(mode)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    let incoming = panel.accept().await.unwrap();
    let mut session = PanelListener::handshake(incoming, async |_| Some(())).await.unwrap().0;
    let started = Instant::now();
    session.ping().await.unwrap();
    eprintln!("panel ping round trip {:?}", started.elapsed());
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    eprintln!("host  connect + hello {}", line.trim());

    idle(&mut session, "connected, idle 30s").await;

    let (mut send, mut recv) = session.connection().open_bi().await.unwrap();
    let started = Instant::now();
    let upload = async {
        let chunk = vec![7; MAX_DATA_CHUNK];
        for _ in 0..TRANSFER / MAX_DATA_CHUNK {
            write_frame(&mut send, FrameKind::Data, &chunk).await.unwrap();
        }
        send.finish().unwrap();
    };
    let download = async {
        let mut received = 0;
        while let Some(frame) = read_frame(&mut recv).await.unwrap() {
            received += frame.payload.len();
        }
        received
    };
    let ((), received) = tokio::join!(upload, download);
    assert_eq!(received, TRANSFER);
    eprintln!("echoed {} MiB in {:?}", TRANSFER >> 20, started.elapsed());
    report("panel", "after transfer");

    idle(&mut session, "idle 30s after transfer").await;

    session.close();
    panel.close().await;
    child.wait().unwrap();
}

/// Pings every 10s, as the panel will.
async fn idle(session: &mut agent_proto::transport::HostSession, stage: &str) {
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(10)).await;
        session.ping().await.unwrap();
    }
    report("panel", stage);
}

async fn host(address: &str, network: Network) {
    report("host", "process start");
    let address: EndpointAddr = serde_json::from_str(address).unwrap();
    let dialer = HostDialer::bind(SecretKey::generate(), &network).await.unwrap();
    report("host", "endpoint bound");

    let started = Instant::now();
    let hello = HostHello {
        protocol: PROTOCOL_VERSION,
        agent_version: "rss".into(),
        instance_id: "rss".into(),
        arch: std::env::consts::ARCH.into(),
        capabilities: vec![Capability::Exec],
    };
    let session = dialer.dial(address, hello).await.unwrap();
    println!("{:?}", started.elapsed());

    let connection = session.connection().clone();
    let control = tokio::spawn(session.serve_control());
    let reports = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(29)).await;
        report("host", "connected, idle 30s");
    });
    if let Ok((mut send, mut recv)) = connection.accept_bi().await {
        while let Ok(Some(frame)) = read_frame(&mut recv).await {
            write_frame(&mut send, frame.kind, &frame.payload).await.unwrap();
        }
        send.finish().ok();
        report("host", "after transfer");
        tokio::time::sleep(Duration::from_secs(29)).await;
        report("host", "idle 30s after transfer");
    }
    control.await.ok();
    reports.await.ok();
    dialer.close().await;
}
