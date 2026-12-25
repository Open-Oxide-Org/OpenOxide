use app::models::{Project, Server, ServerTransport, Service, ServiceKind, User};
use app::services::server_inspection::{PortProtocol, UpdateManager, parse_listening, parse_ufw, parse_updates};
use laravel::model::create;
use laravel::testing::prelude::*;

async fn remote_server(owner: &User) -> laravel::Result<Server> {
    create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: ServerTransport::Ssh,
    })
    .await
}

#[laravel::test]
async fn server_page_lists_the_applications_deployed_on_it(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = remote_server(&owner).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "Storefront",
        slug: "storefront",
    })
    .await?;
    create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;
    create!(Service {
        project_id: project.id,
        name: "elsewhere",
        kind: ServiceKind::App,
    })
    .await?;

    app.get(format!("/servers/{}", server.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .component("ServerShow")
        .equals("server.id", server.id)
        .has_count("applications", 1)
        .equals("applications.0.name", "web")
        .equals("applications.0.project_name", "Storefront");

    Ok(())
}

#[laravel::test]
async fn server_page_is_open_to_the_owner_of_the_local_host_only(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    app.get("/servers").acting_as(&owner).await.assert_ok();
    let local = Server::query()
        .filter(Server::user_id.eq(owner.id) & Server::is_local.eq(Some(true)))
        .first_or_fail()
        .await?;

    app.get(format!("/servers/{}", local.id))
        .acting_as(&owner)
        .await
        .assert_ok()
        .assert_inertia()
        .component("ServerShow")
        .equals("server.is_local", true);
    app.get(format!("/servers/{}", local.id))
        .acting_as(&other)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn server_inspections_are_scoped_to_the_owner(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let other = User::factory().create().await?;
    let server = remote_server(&owner).await?;

    for path in ["", "/firewall", "/updates", "/containers"] {
        app.get(format!("/servers/{}{path}", server.id))
            .acting_as(&other)
            .await
            .assert_forbidden();
    }

    Ok(())
}

#[laravel::test]
async fn inspections_report_an_unreachable_host_instead_of_failing(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = remote_server(&owner).await?;

    for path in ["firewall", "updates"] {
        app.get(format!("/servers/{}/{path}", server.id))
            .acting_as(&owner)
            .await
            .assert_ok()
            .assert_json_path("state", "unavailable");
    }

    Ok(())
}

#[test]
fn ufw_rules_are_read_from_the_table_under_the_ruler() {
    let output = "Status: active\nLogging: on (low)\nDefault: deny (incoming), allow (outgoing), disabled (routed)\n\n\
                  To                         Action      From\n--                         ------      ----\n\
                  22/tcp                     ALLOW IN    Anywhere\n443                        ALLOW IN    10.0.0.0/8\n";
    let rules = parse_ufw(output);

    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].to, "22/tcp");
    assert_eq!(rules[0].action, "ALLOW IN");
    assert_eq!(rules[1].from, "10.0.0.0/8");
}

#[test]
fn listening_sockets_are_deduplicated_and_sorted_by_port() {
    let output = "tcp LISTEN 0 4096 0.0.0.0:443 0.0.0.0:*\n\
                  tcp LISTEN 0 4096 [::]:22 [::]:*\n\
                  udp UNCONN 0 0 127.0.0.53%lo:53 0.0.0.0:*\n\
                  tcp LISTEN 0 4096 0.0.0.0:443 0.0.0.0:*\n";
    let ports = parse_listening(output);

    assert_eq!(
        ports.iter().map(|port| port.port).collect::<Vec<_>>(),
        vec![22, 53, 443]
    );
    assert_eq!(ports[0].address, "::");
    assert_eq!(ports[1].protocol, PortProtocol::Udp);
}

#[test]
fn pending_updates_are_read_per_package_manager() {
    let apt = "Listing...\nopenssl/jammy-updates 3.0.2-18 amd64 [upgradable from: 3.0.2-12]\n";
    let (parsed, packages) = parse_updates(UpdateManager::Apt, apt);
    assert!(parsed);
    assert_eq!(packages[0].name, "openssl");
    assert_eq!(packages[0].current.as_deref(), Some("3.0.2-12"));
    assert_eq!(packages[0].available, "3.0.2-18");

    let dnf = "bash.x86_64    5.2.26-3.fc40    updates\n";
    let (_, packages) = parse_updates(UpdateManager::Dnf, dnf);
    assert_eq!(packages[0].name, "bash");
    assert_eq!(packages[0].available, "5.2.26-3.fc40");

    let (_, packages) = parse_updates(UpdateManager::Pacman, "linux 6.9.1-1 -> 6.9.2-1\n");
    assert_eq!(packages[0].available, "6.9.2-1");

    let (parsed, packages) = parse_updates(UpdateManager::Nix, "anything");
    assert!(!parsed && packages.is_empty());
}
