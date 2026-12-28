//! A private key is stored encrypted and travels only on stdin and in the one response that is for it.

#[path = "support/mesh_host.rs"]
mod mesh_host;

use app::models::{AgentCommand, AuditLog, User, WireguardNetwork, WireguardPeer, WireguardPeerStatus, Workspace};
use app::services::wireguard::sync;
use laravel::model::update;
use laravel::queue;
use laravel::testing::prelude::*;
use mesh_host::{Host, live_server};
use serde_json::json;

const OWN_PUBLIC_KEY: &str = "nwQHKWewX3F+JSitCr3JSYVfwJg1Gc9kU12xjz5HpmM=";

async fn network(app: &Application) -> laravel::Result<(User, WireguardNetwork)> {
    let mut owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    update!(owner {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    app.post("/networks")
        .acting_as(&owner)
        .json(json!({ "name": "private" }))
        .await
        .assert_redirect();
    let network = WireguardNetwork::query().first().await?.expect("created");
    Ok((owner, network))
}

fn key_of(peer: &WireguardPeer) -> String {
    peer.private_key_encrypted.as_deref().expect("held").to_string()
}

#[laravel::test]
async fn a_server_key_reaches_the_host_on_stdin_and_nothing_else(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let mut host = Host::default();
    let (owner, network) = network(&app).await?;
    let server = live_server(&owner, "edge", "203.0.113.9").await?;
    let join = app
        .post(format!("/networks/{}/peers", network.id))
        .acting_as(&owner)
        .json(json!({ "kind": "server", "server_id": server.id }));
    let response = host.serve(async { join.await }).await;
    response.assert_status(201);
    let peer = WireguardPeer::query().first().await?.expect("joined");
    let secret = key_of(&peer);
    assert_eq!(response.json(), json!({ "id": peer.id }));

    // A host that echoes the key back in its complaint.
    host.failing.push((
        server.id,
        "systemctl start wg-quick",
        format!("Key is not the correct length: `{secret}`"),
    ));
    host.serve(sync::run(network.id)).await?;

    let failed = WireguardPeer::query().find_or_fail(peer.id).await?;
    assert_eq!(failed.status, WireguardPeerStatus::Failed);
    let error = failed.last_error.clone().expect("why");
    assert!(error.contains("[private key]"), "{error}");
    assert!(!error.contains(&secret));

    let seen = host.seen.lock().unwrap().clone();
    assert!(seen.iter().all(|command| !command.script.contains(&secret)));
    let carried: Vec<_> = seen
        .iter()
        .filter(|command| command.stdin.as_deref().is_some_and(|stdin| stdin.contains(&secret)))
        .collect();
    assert_eq!(carried.len(), 1);
    assert!(carried[0].script.starts_with("dd of=/etc/wireguard/oxwg0.conf."));
    assert!(host.ran(server.id, "install -m 0600 /dev/null /etc/wireguard/oxwg0.conf."));
    assert!(!host.ran(server.id, "tee "));

    for command in AgentCommand::query().get().await? {
        let rendered = format!("{command:?}{}", serde_json::to_string(&command)?);
        assert!(!rendered.contains(&secret));
        // Only the fake's own complaint may echo it, as a real host's would.
        if !command.payload.contains("systemctl start") && !command.payload.contains("systemctl' 'start") {
            assert!(!command.output().await.contains(&secret));
        }
    }
    assert!(!format!("{failed:?}").contains(&secret));
    assert!(!serde_json::to_string(&failed)?.contains(&secret));
    for log in AuditLog::query().get().await? {
        assert!(!format!("{log:?}").contains(&secret));
    }

    // Read as decoded props: the page's HTML escapes base64, which would hide a leak.
    let page = app.get("/networks").acting_as(&owner).await;
    page.assert_ok();
    let props = page.assert_inertia();
    let peers = props.prop("peers").expect("peers");
    assert_eq!(peers[0]["public_key"], failed.public_key.as_str());
    for name in ["network", "peers", "availableServers"] {
        assert!(!props.prop(name).expect("a prop").to_string().contains(&secret));
    }
    let section = app
        .get(format!("/servers/{}/network", server.id))
        .acting_as(&owner)
        .await;
    section.assert_ok();
    let section = section.json();
    assert_eq!(section["peer"]["public_key"], failed.public_key.as_str());
    assert!(!section.to_string().contains(&secret));

    Ok(())
}

#[laravel::test]
async fn a_device_config_is_never_cached_and_each_view_is_audited(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (owner, network) = network(&app).await?;
    let peers = format!("/networks/{}/peers", network.id);
    app.post(&peers)
        .acting_as(&owner)
        .json(json!({ "kind": "device", "name": "phone" }))
        .await
        .assert_status(201);
    let phone = WireguardPeer::query().first().await?.expect("added");
    let secret = key_of(&phone);

    let response = app.get(format!("{peers}/{}/config", phone.id)).acting_as(&owner).await;
    response
        .assert_ok()
        .assert_header("cache-control", "no-store")
        .assert_json_path("complete", true);
    let body = response.json();
    assert!(body["config"].as_str().expect("config").contains(&secret));
    let page = app.get("/networks").acting_as(&owner).await;
    let listed = page.assert_inertia().prop("peers").expect("peers").to_string();
    assert!(listed.contains("phone") && !listed.contains(&secret));

    let logs = AuditLog::query().get().await?;
    assert!(logs.iter().any(|log| log.action == "network.config_viewed"));
    assert!(logs.iter().all(|log| !format!("{log:?}").contains(&secret)));

    let stranger = User::factory().create().await?;
    app.get(format!("{peers}/{}/config", phone.id))
        .acting_as(&stranger)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn a_pasted_public_key_leaves_the_panel_with_no_private_key(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let (owner, network) = network(&app).await?;
    let peers = format!("/networks/{}/peers", network.id);
    app.post(&peers)
        .acting_as(&owner)
        .json(json!({ "kind": "device", "name": "laptop", "public_key": OWN_PUBLIC_KEY }))
        .await
        .assert_status(201);
    let laptop = WireguardPeer::query().first().await?.expect("added");
    assert!(laptop.private_key_encrypted.is_none());

    app.get(format!("{peers}/{}/config", laptop.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_header("cache-control", "no-store")
        .assert_json_path("complete", false)
        .assert_see("PrivateKey = <your private key>");

    app.post(&peers)
        .acting_as(&owner)
        .json(json!({ "kind": "device", "name": "bad", "public_key": "nope" }))
        .await
        .assert_status(422);

    Ok(())
}
