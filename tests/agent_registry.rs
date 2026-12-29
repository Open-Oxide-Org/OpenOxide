//! A redialed host replaces its stale link; tearing the stale session down must never unregister the live one.

mod support;

use agent_proto::message::HostHello;
use agent_proto::transport::{HostDialer, HostSession, PanelListener};
use agent_proto::{EndpointAddr, PROTOCOL_VERSION, SecretKey};
use app::services::agent::AgentRegistry;
use app::services::agent::registry::Link;
use support::loopback;
use tokio::sync::oneshot;

/// A real link, with the host end kept answering.
async fn session() -> (HostSession, PanelListener, HostDialer) {
    let panel = PanelListener::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let address = EndpointAddr::new(panel.endpoint().id()).with_ip_addr(panel.endpoint().bound_sockets()[0]);
    let host = HostDialer::bind(SecretKey::generate(), &loopback()).await.unwrap();
    let hello = HostHello {
        protocol: PROTOCOL_VERSION,
        agent_version: "test".into(),
        instance_id: "registry".into(),
        arch: "x86_64".into(),
        capabilities: Vec::new(),
    };
    let dialer = host.clone();
    tokio::spawn(async move { dialer.dial(address, hello).await.unwrap().serve_control().await });
    let incoming = panel.accept().await.unwrap();
    let (session, ()) = PanelListener::handshake(incoming, async |_| Some(())).await.unwrap();
    (session, panel, host)
}

fn link(session: &HostSession) -> (Link, oneshot::Receiver<()>) {
    let (replaced, signalled) = oneshot::channel();
    let client = session.client();
    (Link { client, replaced }, signalled)
}

#[tokio::test]
async fn a_replaced_link_cannot_unregister_the_link_that_replaced_it() {
    let registry = AgentRegistry::default();
    let (session, _panel, _host) = session().await;
    let (old, old_replaced) = link(&session);
    let (new, mut new_replaced) = link(&session);

    let first = registry.register(7, old);
    let second = registry.register(7, new);
    assert_ne!(first, second);
    old_replaced.await.expect("the stale link is told it was replaced");
    assert!(new_replaced.try_recv().is_err(), "the new link is not told anything");

    // The stale session finishes after the redial and must not tear down the live link.
    assert!(!registry.remove(7, first));
    assert!(registry.is_connected(7));
    assert!(registry.client(7).is_some());

    assert!(registry.remove(7, second));
    assert!(!registry.is_connected(7));
}
