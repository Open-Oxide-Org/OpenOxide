//! Joining, leaving and repairing the private mesh against a stand-in host.

#[path = "support/mesh_host.rs"]
mod mesh_host;

use app::actions::server_leases;
use app::models::{
    AuditLog, Server, SwarmAddressSource, User, WireguardNetwork, WireguardPeer, WireguardPeerStatus, Workspace,
};
use app::services::swarm::address;
use app::services::wireguard::sync;
use laravel::cache;
use laravel::model::update;
use laravel::queue::{self, QueueFake};
use laravel::testing::prelude::*;
use mesh_host::{Host, live_server};
use serde_json::json;

struct Mesh {
    owner: User,
    network: WireguardNetwork,
    edge: Server,
    core: Server,
    _queue: QueueFake,
}

async fn owner() -> laravel::Result<User> {
    let mut owner = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    update!(owner {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    Ok(owner)
}

async fn mesh(app: &Application) -> laravel::Result<Mesh> {
    let queue = queue::fake();
    let owner = owner().await?;
    let edge = live_server(&owner, "edge", "93.184.216.34").await?;
    let core = live_server(&owner, "core", "93.184.216.35").await?;
    app.post("/networks")
        .acting_as(&owner)
        .json(json!({ "name": "private" }))
        .await
        .assert_redirect();
    let network = WireguardNetwork::query()
        .first()
        .await?
        .expect("the network was created");
    Ok(Mesh {
        owner,
        network,
        edge,
        core,
        _queue: queue,
    })
}

impl Mesh {
    fn peers_path(&self) -> String {
        format!("/networks/{}/peers", self.network.id)
    }

    async fn add(&self, app: &Application, host: &Host, server: &Server) {
        let request = app
            .post(self.peers_path())
            .acting_as(&self.owner)
            .json(json!({ "kind": "server", "server_id": server.id }));
        host.serve(async { request.await }).await.assert_status(201);
    }

    async fn sync(&self, host: &Host) -> laravel::Result<bool> {
        host.serve(sync::run(self.network.id)).await
    }

    async fn peer(&self, server: &Server) -> laravel::Result<Option<WireguardPeer>> {
        WireguardPeer::query()
            .filter(WireguardPeer::server_id.eq(Some(server.id)))
            .first()
            .await
    }

    async fn revision(&self) -> laravel::Result<i32> {
        Ok(WireguardNetwork::query().find_or_fail(self.network.id).await?.revision)
    }

    async fn joined(app: &Application, host: &Host) -> laravel::Result<Mesh> {
        let mesh = mesh(app).await?;
        mesh.add(app, host, &mesh.edge).await;
        mesh.add(app, host, &mesh.core).await;
        mesh.sync(host).await?;
        host.clear();
        Ok(mesh)
    }
}

#[laravel::test]
async fn joining_brings_both_servers_up_and_points_them_at_each_other(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mesh = mesh(&app).await?;
    mesh.add(&app, &host, &mesh.edge).await;
    mesh.add(&app, &host, &mesh.core).await;
    assert!(
        !host.ran(mesh.edge.id, "systemctl start"),
        "a preflight changes nothing"
    );
    assert!(!host.ran(mesh.edge.id, "install "));
    mesh._queue.assert_pushed::<app::jobs::SyncWireguardNetwork>();

    assert!(mesh.sync(&host).await?);

    for (server, address) in [(&mesh.edge, "10.210.0.1"), (&mesh.core, "10.210.0.2")] {
        let peer = mesh.peer(server).await?.expect("joined");
        assert_eq!(peer.status, WireguardPeerStatus::Active, "{:?}", peer.last_error);
        assert_eq!(peer.address, address);
        assert_eq!(peer.applied_revision, mesh.revision().await?);
        assert!(host.ran(server.id, "systemd-run"), "a first join arms a rollback");
        assert!(host.ran(server.id, "systemctl stop openoxide-wg-rollback.timer"));
        assert!(host.ran(server.id, "systemctl enable wg-quick@oxwg0"));
    }
    let config = host.config(mesh.edge.id).expect("a config was written");
    assert!(config.contains("Address = 10.210.0.1/24"));
    assert!(config.contains("Table = off"));
    assert!(config.contains("AllowedIPs = 10.210.0.2/32"));
    assert!(config.contains("Endpoint = 93.184.216.35:51820"));
    assert!(!config.contains("PersistentKeepalive"), "both sides can be dialled");
    let added = AuditLog::query()
        .filter(AuditLog::action.eq("network.peer_added"))
        .count()
        .await?;
    assert_eq!(added, 2);

    Ok(())
}

#[laravel::test]
async fn leaving_drops_the_key_elsewhere_and_cleans_the_host(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mesh = Mesh::joined(&app, &host).await?;
    let core = mesh.peer(&mesh.core).await?.expect("joined");

    app.delete(format!("{}/{}", mesh.peers_path(), core.id))
        .acting_as(&mesh.owner)
        .await
        .assert_status(204);
    mesh.sync(&host).await?;

    let config = host.config(mesh.edge.id).expect("the other server was rewritten");
    assert!(!config.contains(&core.public_key));
    assert!(host.ran(mesh.edge.id, "systemctl reload wg-quick@oxwg0"));
    assert!(!host.ran(mesh.edge.id, "systemctl restart"));
    assert!(
        !host.ran(mesh.edge.id, "systemd-run"),
        "only a first join arms a rollback"
    );
    assert!(host.ran(mesh.core.id, "systemctl --now disable wg-quick@oxwg0"));
    assert!(host.ran(mesh.core.id, "rm -f /etc/wireguard/oxwg0.conf"));
    assert!(mesh.peer(&mesh.core).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn one_failing_server_is_rolled_back_and_waits_for_a_retry(app: Application) -> laravel::Result<()> {
    let mut host = Host::default();
    let mesh = mesh(&app).await?;
    mesh.add(&app, &host, &mesh.edge).await;
    mesh.add(&app, &host, &mesh.core).await;
    host.failing
        .push((mesh.core.id, "systemctl start wg-quick", "Job failed.".into()));

    mesh.sync(&host).await?;

    let edge = mesh.peer(&mesh.edge).await?.expect("row");
    let core = mesh.peer(&mesh.core).await?.expect("row");
    assert_eq!(edge.status, WireguardPeerStatus::Active);
    assert_eq!(core.status, WireguardPeerStatus::Failed);
    assert_eq!(core.applied_revision, 0);
    assert!(core.last_error.expect("why").contains("Job failed."));
    assert!(host.ran(mesh.core.id, "ip link delete dev oxwg0"));
    assert!(host.ran(mesh.core.id, "rm -f /etc/wireguard/oxwg0.conf"));

    host.clear();
    mesh.sync(&host).await?;
    assert!(
        !host.ran(mesh.core.id, "wg-quick"),
        "a refusal is not repeated on its own"
    );

    host.failing.clear();
    app.post(format!("/networks/{}/syncs", mesh.network.id))
        .acting_as(&mesh.owner)
        .await
        .assert_status(202);
    mesh.sync(&host).await?;
    assert_eq!(
        mesh.peer(&mesh.core).await?.expect("row").status,
        WireguardPeerStatus::Active
    );

    Ok(())
}

#[laravel::test]
async fn an_offline_server_stays_pending_while_the_others_converge(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mut mesh = mesh(&app).await?;
    mesh.add(&app, &host, &mesh.edge).await;
    mesh.add(&app, &host, &mesh.core).await;
    host.clear();
    update!(mesh.core {
        last_heartbeat_at: None,
        agent_connected_at: None,
        agent_status: app::models::AgentStatus::Disconnected,
    })
    .await?;

    mesh.sync(&host).await?;

    assert_eq!(
        mesh.peer(&mesh.edge).await?.expect("row").status,
        WireguardPeerStatus::Active
    );
    let core = mesh.peer(&mesh.core).await?.expect("row");
    assert_eq!(core.status, WireguardPeerStatus::Pending);
    assert!(core.last_error.is_some());
    assert!(host.scripts(mesh.core.id).is_empty());

    update!(mesh.core {
        last_heartbeat_at: Some(laravel::now()),
        agent_connected_at: Some(laravel::now()),
        agent_status: app::models::AgentStatus::Connected,
    })
    .await?;
    mesh.sync(&host).await?;
    assert_eq!(
        mesh.peer(&mesh.core).await?.expect("row").status,
        WireguardPeerStatus::Active
    );

    Ok(())
}

#[laravel::test]
async fn a_held_lock_or_lease_keeps_a_second_pass_off_the_hosts(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mesh = mesh(&app).await?;
    mesh.add(&app, &host, &mesh.edge).await;
    host.clear();

    let lock = cache::lock(&sync::lock_name(mesh.network.id), 1.minutes())?;
    assert!(lock.acquire().await?);
    assert!(!mesh.sync(&host).await?);
    assert!(host.scripts(mesh.edge.id).is_empty());
    lock.release().await?;

    assert!(server_leases::claim(mesh.edge.id, "another operation", 600).await?);
    assert!(mesh.sync(&host).await?);
    assert!(host.scripts(mesh.edge.id).is_empty());
    assert_eq!(
        mesh.peer(&mesh.edge).await?.expect("row").status,
        WireguardPeerStatus::Pending
    );

    Ok(())
}

#[laravel::test]
async fn a_preflight_problem_refuses_the_join_and_changes_nothing(app: Application) -> laravel::Result<()> {
    let mut host = Host::default();
    let mesh = mesh(&app).await?;
    host.routes = "10.210.0.0/16 dev eth1 proto kernel scope link\n";
    host.listening = "udp UNCONN 0 0 0.0.0.0:51820 0.0.0.0:*\n";
    host.foreign.insert(mesh.edge.id);

    let preflight = app
        .post(format!("/networks/{}/preflights", mesh.network.id))
        .acting_as(&mesh.owner)
        .json(json!({ "server_id": mesh.edge.id }));
    host.serve(async { preflight.await })
        .await
        .assert_ok()
        .assert_json_path("suggested_port", 51821)
        .assert_json_path("problems.0.code", "foreign_interface")
        .assert_json_path("problems.1.code", "subnet_conflict")
        .assert_json_path("problems.2.code", "port_in_use");

    let join = app
        .post(mesh.peers_path())
        .acting_as(&mesh.owner)
        .json(json!({ "kind": "server", "server_id": mesh.edge.id }));
    host.serve(async { join.await })
        .await
        .assert_status(409)
        .assert_json_path("code", "preflight_failed");
    assert!(mesh.peer(&mesh.edge).await?.is_none());
    assert!(!host.ran(mesh.edge.id, "install "));
    assert!(!host.ran(mesh.edge.id, "systemctl"));

    Ok(())
}

#[laravel::test]
async fn a_removed_device_is_kept_until_every_server_has_dropped_it(app: Application) -> laravel::Result<()> {
    let mut host = Host::default();
    let mesh = Mesh::joined(&app, &host).await?;
    app.post(mesh.peers_path())
        .acting_as(&mesh.owner)
        .json(json!({ "kind": "device", "name": "laptop" }))
        .await
        .assert_status(201);
    mesh.sync(&host).await?;
    let device = WireguardPeer::query()
        .filter(WireguardPeer::name.eq("laptop"))
        .first()
        .await?
        .expect("the device");
    host.failing
        .push((mesh.core.id, "systemctl reload wg-quick", "busy".into()));

    app.delete(format!("{}/{}", mesh.peers_path(), device.id))
        .acting_as(&mesh.owner)
        .await
        .assert_status(204);
    mesh.sync(&host).await?;
    let kept = WireguardPeer::find(device.id).await?.expect("core still has its key");
    assert_eq!(kept.status, WireguardPeerStatus::Removing);

    host.failing.clear();
    app.post(format!("/networks/{}/syncs", mesh.network.id))
        .acting_as(&mesh.owner)
        .await
        .assert_status(202);
    mesh.sync(&host).await?;
    assert!(WireguardPeer::find(device.id).await?.is_none());

    Ok(())
}

#[laravel::test]
async fn statistics_are_read_without_dumping_the_interface(app: Application) -> laravel::Result<()> {
    let mut host = Host::default();
    let mesh = Mesh::joined(&app, &host).await?;
    let core = mesh.peer(&mesh.core).await?.expect("joined");
    host.handshakes
        .insert(mesh.edge.id, format!("{}\t1700000000\n", core.public_key));
    host.transfers
        .insert(mesh.edge.id, format!("{}\t10\t20\n", core.public_key));

    mesh.sync(&host).await?;

    let edge = mesh.peer(&mesh.edge).await?.expect("row");
    assert_eq!((edge.rx_bytes, edge.tx_bytes), (10, 20));
    assert!(edge.last_handshake_at.is_some());
    assert!(!host.ran(mesh.edge.id, "dump"));
    assert!(!host.ran(mesh.edge.id, "showconf"));

    Ok(())
}

#[laravel::test]
async fn deleting_a_server_takes_it_off_the_mesh_first(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mesh = Mesh::joined(&app, &host).await?;
    let before = mesh.revision().await?;

    let delete = app.delete(format!("/servers/{}", mesh.core.id)).acting_as(&mesh.owner);
    host.serve(async { delete.await }).await;

    assert!(host.ran(mesh.core.id, "rm -f /etc/wireguard/oxwg0.conf"));
    assert!(Server::find(mesh.core.id).await?.is_none());
    assert!(mesh.peer(&mesh.core).await?.is_none());
    assert!(mesh.revision().await? > before);

    Ok(())
}

#[laravel::test]
async fn swarm_uses_the_mesh_only_when_someone_chooses_it(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mut mesh = mesh(&app).await?;
    let path = format!("/servers/{}/swarm/address", mesh.edge.id);
    app.post(&path)
        .acting_as(&mesh.owner)
        .json(json!({ "source": "mesh" }))
        .await
        .assert_status(409)
        .assert_json_path("code", "not_on_network");

    mesh.add(&app, &host, &mesh.edge).await;
    mesh.sync(&host).await?;
    let joined = Server::query().find_or_fail(mesh.edge.id).await?;
    assert_eq!(joined.swarm_address_source, SwarmAddressSource::Public);

    app.post(&path)
        .acting_as(&mesh.owner)
        .json(json!({ "source": "mesh" }))
        .await
        .assert_ok()
        .assert_json_path("cluster_moved", false);
    let chosen = Server::query().find_or_fail(mesh.edge.id).await?;
    assert_eq!(chosen.swarm_address_source, SwarmAddressSource::Mesh);

    // A running cluster on the mesh keeps the server on the network.
    update!(mesh.edge {
        swarm_state: Some("active"),
        swarm_address_source: SwarmAddressSource::Mesh,
    })
    .await?;
    let peer = mesh.peer(&mesh.edge).await?.expect("joined");
    app.delete(format!("{}/{}", mesh.peers_path(), peer.id))
        .acting_as(&mesh.owner)
        .await
        .assert_status(409)
        .assert_json_path("code", "swarm_on_mesh");

    Ok(())
}

#[laravel::test]
async fn a_node_joins_a_mesh_cluster_only_from_the_same_mesh(app: Application) -> laravel::Result<()> {
    let host = Host::default();
    let mesh = mesh(&app).await?;
    mesh.add(&app, &host, &mesh.edge).await;
    mesh.sync(&host).await?;

    let public = address::join_address(&mesh.core, &mesh.edge, "93.184.216.34")
        .await
        .expect("a public cluster");
    assert_eq!(public.source, SwarmAddressSource::Public);
    let refused = address::join_address(&mesh.core, &mesh.edge, "10.210.0.1").await;
    assert!(refused.expect_err("not on the mesh").contains("private network"));

    mesh.add(&app, &host, &mesh.core).await;
    mesh.sync(&host).await?;
    let joined = address::join_address(&mesh.core, &mesh.edge, "10.210.0.1")
        .await
        .expect("both on the mesh");
    assert_eq!(joined.address.as_deref(), Some("10.210.0.2"));
    assert_eq!(joined.source, SwarmAddressSource::Mesh);

    Ok(())
}
