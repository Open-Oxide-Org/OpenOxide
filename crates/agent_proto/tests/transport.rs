use std::net::{Ipv4Addr, SocketAddr};

use agent_proto::message::{Capability, HostHello};
use agent_proto::transport::{CloseCode, HostDialer, LinkPath, Network, PanelListener, RelayChoice, TransportError};
use agent_proto::{EndpointAddr, EndpointId, PROTOCOL_VERSION, SecretKey};

fn loopback() -> Network {
    Network {
        relay: RelayChoice::Disabled,
        bind: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
    }
}

fn hello(protocol: u16) -> HostHello {
    HostHello {
        protocol,
        agent_version: "test".into(),
        instance_id: "instance-1".into(),
        arch: "x86_64".into(),
        capabilities: vec![Capability::Exec, Capability::Pty],
    }
}

async fn panel() -> (PanelListener, EndpointAddr) {
    let panel = PanelListener::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let endpoint = panel.endpoint();
    let address = EndpointAddr::new(endpoint.id()).with_ip_addr(endpoint.bound_sockets()[0]);
    (panel, address)
}

async fn host() -> HostDialer {
    HostDialer::bind(SecretKey::generate(), &loopback()).await.unwrap()
}

#[tokio::test]
async fn a_paired_host_says_hello_and_answers_pings() {
    let (panel, address) = panel().await;
    let host = host().await;
    let expected = host.id();

    let serve = tokio::spawn({
        let host = host.clone();
        async move {
            host.dial(address, hello(PROTOCOL_VERSION))
                .await
                .unwrap()
                .serve_control()
                .await
        }
    });
    let incoming = panel.accept().await.unwrap();
    let mut session = PanelListener::handshake(incoming, async |id| (id == expected).then_some(()))
        .await
        .unwrap()
        .0;

    assert_eq!(session.id(), expected);
    let (path, _) = LinkPath::selected(session.connection()).expect("a selected path");
    assert!(
        matches!(path, LinkPath::Direct(address) if address.ip().is_loopback()),
        "{path}"
    );
    assert_eq!(session.hello(), &hello(PROTOCOL_VERSION));
    for seq in 1..=3 {
        let pong = session.ping().await.unwrap();
        assert_eq!((pong.seq, pong.instance_id.as_str()), (seq, "instance-1"));
    }

    session.close();
    let ended = serve.await.unwrap();
    assert!(matches!(ended, TransportError::Closed(CloseCode::Normal)), "{ended:?}");
    host.close().await;
    panel.close().await;
}

#[tokio::test]
async fn an_unpaired_host_is_turned_away() {
    let (panel, address) = panel().await;
    let host = host().await;
    let paired: EndpointId = SecretKey::generate().public();

    let dial = tokio::spawn({
        let host = host.clone();
        async move { host.dial(address, hello(PROTOCOL_VERSION)).await }
    });
    let incoming = panel.accept().await.unwrap();
    let refused = PanelListener::handshake(incoming, async |id| (id == paired).then_some(())).await;

    assert!(matches!(refused, Err(TransportError::Unauthorized(id)) if id == host.id()));
    let seen = dial.await.unwrap();
    assert!(
        matches!(seen, Err(TransportError::Closed(CloseCode::Unauthorized))),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_host_does_not_connect_to_an_impostor() {
    let (panel, address) = panel().await;
    let host = host().await;
    let mut pinned = EndpointAddr::new(SecretKey::generate().public());
    pinned.addrs = address.addrs;

    tokio::spawn(async move {
        let incoming = panel.accept().await.unwrap();
        PanelListener::handshake(incoming, async |_| Some(())).await
    });

    let refused = host.dial(pinned, hello(PROTOCOL_VERSION)).await;
    assert!(matches!(refused, Err(TransportError::Connect(_))), "{refused:?}");
}

#[tokio::test]
async fn a_host_on_another_protocol_is_refused() {
    let (panel, address) = panel().await;
    let host = host().await;

    let serve = tokio::spawn(async move {
        let session = host.dial(address, hello(PROTOCOL_VERSION + 1)).await.unwrap();
        session.serve_control().await
    });
    let incoming = panel.accept().await.unwrap();
    let refused = PanelListener::handshake(incoming, async |_| Some(())).await;

    assert!(
        matches!(refused, Err(TransportError::VersionMismatch(2))),
        "{refused:?}"
    );
    let ended = serve.await.unwrap();
    assert!(
        matches!(ended, TransportError::Closed(CloseCode::VersionMismatch)),
        "{ended:?}"
    );
}

#[test]
fn the_relay_setting_takes_default_disabled_or_an_https_url() {
    assert_eq!(RelayChoice::parse("").unwrap(), RelayChoice::Default);
    assert_eq!(RelayChoice::parse("default").unwrap(), RelayChoice::Default);
    assert_eq!(RelayChoice::parse("disabled").unwrap(), RelayChoice::Disabled);
    assert!(matches!(
        RelayChoice::parse("https://relay.example.com").unwrap(),
        RelayChoice::Custom(_)
    ));
    for invalid in ["off", "http://relay.example.com", "https://"] {
        assert!(RelayChoice::parse(invalid).is_err(), "{invalid}");
    }
}
