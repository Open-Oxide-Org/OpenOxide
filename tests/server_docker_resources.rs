//! The Docker tab's images, volumes and networks, answered by a fake agent. No Docker runs.

use app::http::dto::docker::DockerUsage;
use app::models::{
    AgentCommand, AgentCommandStatus, AgentStatus, AuditLog, Deployment, DeploymentStatus, Project, Server, Service,
    ServiceMount, User, Workspace, WorkspaceRole,
};
use app::services::log_files::{self, LogKind};
use laravel::cache;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::{Value, json};

/// What the fake agent says to one `docker` command.
type Reply = (bool, String);

/// Answers every command `reply` is asked about until the request finishes, keeping each command.
async fn answer(ran: &mut Vec<Vec<String>>, reply: impl Fn(&[String]) -> Reply) -> laravel::Result<()> {
    loop {
        let pending = AgentCommand::query()
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .get()
            .await?;
        for mut command in pending {
            let payload: Value = serde_json::from_str(&command.payload)?;
            let args = arguments(&payload);
            let (succeeded, output) = reply(&args);
            ran.push(args);
            let log_path = LogKind::AgentCommand.path(command.id);
            log_files::write(&log_path, &output).await?;
            update!(command {
                status: if succeeded {
                    AgentCommandStatus::Succeeded
                } else {
                    AgentCommandStatus::Failed
                },
                exit_code: Some(if succeeded { 0 } else { 1 }),
                log_path: Some(log_path.as_str()),
                finished_at: Some(laravel::now()),
            })
            .await?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

fn arguments(payload: &Value) -> Vec<String> {
    match payload {
        Value::Object(fields) => match fields.get("args") {
            Some(args) => serde_json::from_value(args.clone()).unwrap_or_default(),
            None => fields
                .values()
                .map(arguments)
                .find(|args| !args.is_empty())
                .unwrap_or_default(),
        },
        _ => Vec::new(),
    }
}

async fn served(
    request: impl IntoFuture<Output = TestResponse>,
    reply: impl Fn(&[String]) -> Reply,
) -> (TestResponse, Vec<Vec<String>>) {
    let mut ran = Vec::new();
    let response = tokio::select! {
        response = request.into_future() => response,
        stopped = answer(&mut ran, reply) => panic!("the fake agent stopped: {stopped:?}"),
    };
    (response, ran)
}

async fn server_of(owner: &User, name: &str) -> laravel::Result<Server> {
    let mut server = create!(Server {
        user_id: owner.id,
        name: name,
        host: "10.0.0.14",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;
    Ok(server)
}

async fn scene() -> laravel::Result<(User, Server)> {
    let owner = User::factory().create().await?;
    let server = server_of(&owner, "edge").await?;
    Ok((owner, server))
}

async fn service_on(owner: &User, server: &Server, name: &str) -> laravel::Result<Service> {
    let project = create!(Project {
        user_id: owner.id,
        name: name,
        slug: name,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: name,
    })
    .await?;
    update!(service {
        server_id: Some(server.id),
    })
    .await?;
    Ok(service)
}

fn url(server: &Server, suffix: &str) -> String {
    format!("/servers/{}/docker{suffix}", server.id)
}

async fn audits() -> laravel::Result<Vec<(String, String)>> {
    Ok(AuditLog::query()
        .order_by(AuditLog::id.asc())
        .get()
        .await?
        .into_iter()
        .filter(|log| log.action.starts_with("server."))
        .map(|log| (log.action, log.metadata.unwrap_or_default()))
        .collect())
}

/// A container as the attachment inspect prints it; stopped or running makes no difference there.
#[derive(Clone, Default)]
struct Holder {
    name: String,
    image: &'static str,
    volume: &'static str,
    network: &'static str,
}

#[derive(Clone, Default)]
struct Host {
    containers: Vec<Holder>,
    /// ID, repository, tag.
    images: Vec<(&'static str, &'static str, &'static str)>,
    /// Name and compose project label.
    volumes: Vec<(String, String)>,
    networks: Vec<&'static str>,
}

fn holder(name: &str) -> Holder {
    Holder {
        name: name.into(),
        ..Holder::default()
    }
}

fn volume(name: &str) -> (String, String) {
    (name.into(), String::new())
}

fn lines(rows: impl Iterator<Item = Value>) -> String {
    rows.map(|row| row.to_string() + "\n").collect()
}

impl Host {
    /// Lists and inspects what the host holds and accepts every change.
    fn reply(&self) -> impl Fn(&[String]) -> Reply + '_ {
        move |args| {
            let asked = |name: &str| args.iter().any(|arg| arg == name);
            let output = match (args[0].as_str(), args[1].as_str()) {
                ("container", "ls") => (0..self.containers.len()).map(|index| format!("c{index}\n")).collect(),
                ("container", "inspect") => lines(
                    self.containers
                        .iter()
                        .enumerate()
                        .filter(|(index, container)| asked(&format!("c{index}")) || asked(&container.name))
                        .map(|(index, container)| {
                            // `containers::find` reads a fuller row than the attachment format.
                            json!({
                                "id": format!("c{index}"), "name": format!("/{}", container.name),
                                "state": "exited", "health": "", "started_at": "", "ports": null,
                                "image": container.image,
                                "mounts": [{ "Type": "volume", "Name": container.volume }],
                                "networks": { container.network: { "NetworkID": "" } },
                                "service_label": "", "project": "", "working_dir": "", "stack": "", "swarm_task": "",
                            })
                        }),
                ),
                ("image", "ls") => lines(self.images.iter().map(|(id, repository, tag)| {
                    json!({
                        "ID": id, "Repository": repository, "Tag": tag, "Size": "10MB",
                        "CreatedAt": "2026-12-01 10:00:00 +0530 IST",
                    })
                })),
                ("volume", "ls") => lines(self.volumes.iter().map(|(name, _)| json!({ "Name": name }))),
                ("volume", "inspect") => {
                    let volumes: Vec<Value> = self
                        .volumes
                        .iter()
                        .filter(|(name, _)| asked(name))
                        .map(|(name, project)| {
                            json!({
                                "Name": name, "Driver": "local", "Mountpoint": format!("/v/{name}"),
                                "Labels": { "com.docker.compose.project": project }, "Options": null,
                            })
                        })
                        .collect();
                    Value::from(volumes).to_string()
                }
                ("network", "ls") => lines(
                    self.networks
                        .iter()
                        .map(|name| json!({ "ID": format!("id-{name}"), "Name": name })),
                ),
                ("network", "inspect") => {
                    let networks: Vec<Value> = self
                        .networks
                        .iter()
                        .filter(|name| asked(&format!("id-{name}")))
                        .map(|name| {
                            json!({
                                "Id": format!("id-{name}"), "Name": name, "Driver": "bridge", "Scope": "local",
                                "IPAM": { "Config": [{ "Subnet": "10.5.0.0/24" }] },
                            })
                        })
                        .collect();
                    Value::from(networks).to_string()
                }
                _ => String::new(),
            };
            (true, output)
        }
    }
}

/// The commands that changed something.
fn changes(ran: &[Vec<String>]) -> Vec<String> {
    ran.iter()
        .filter(|args| !matches!(args[1].as_str(), "ls" | "inspect"))
        .map(|args| args.join(" "))
        .collect()
}

fn ids(items: &Value) -> Vec<&str> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect()
}

async fn mounted(service: &Service, volume: &str) -> laravel::Result<()> {
    create!(ServiceMount {
        service_id: service.id,
        mount_type: "volume",
        source: volume,
        target: "/data",
    })
    .await?;
    Ok(())
}

async fn refused(response: impl IntoFuture<Output = TestResponse>, host: &Host, code: &str) {
    let (response, ran) = served(response, host.reply()).await;
    response.assert_status(409).assert_json_path("code", code);
    assert_eq!(changes(&ran), Vec::<String>::new());
}

#[laravel::test]
async fn members_change_no_resource(app: Application) -> laravel::Result<()> {
    let (owner, mut server) = scene().await?;
    let mut member = User::factory().create().await?;
    let workspace = Workspace::open(&owner, "Ops", false).await?;
    workspace.join(&member, WorkspaceRole::Member).await?;
    update!(member {
        active_workspace_id: Some(workspace.id),
    })
    .await?;
    update!(server {
        workspace_id: Some(workspace.id),
    })
    .await?;

    app.post(url(&server, "/images"))
        .acting_as(&member)
        .json(json!({ "reference": "nginx" }))
        .await
        .assert_forbidden();
    app.post(url(&server, "/volumes/prunes"))
        .acting_as(&member)
        .json(json!({ "ids": ["data"] }))
        .await
        .assert_forbidden();
    app.delete(url(&server, "/networks/abc"))
        .acting_as(&member)
        .await
        .assert_forbidden();
    assert!(audits().await?.is_empty());
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn a_volume_prune_keeps_service_data_and_the_panels(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let shop = service_on(&owner, &server, "shop").await?;
    // Moved away: its compose volume stayed behind on this host.
    let moved = service_on(&owner, &server_of(&owner, "other").await?, "moved").await?;
    mounted(&shop, "shop_db").await?;
    let left_behind = format!("{}_cache", moved.id);
    let host = Host {
        // A stopped container still holds its volume.
        containers: vec![Holder {
            volume: "held",
            ..holder("stopped-worker")
        }],
        volumes: vec![
            volume("scratch"),
            volume("held"),
            volume("shop_db"),
            (left_behind.clone(), moved.id.to_string()),
            volume("openoxide-storage"),
            ("openoxide_storage".into(), "openoxide".into()),
        ],
        ..Host::default()
    };
    let kept = [
        "shop_db",
        left_behind.as_str(),
        "openoxide-storage",
        "openoxide_storage",
    ];

    let (response, _) = served(app.get(url(&server, "/volumes/prunes")).acting_as(&owner), host.reply()).await;
    let preview = response.assert_ok().json();
    assert_eq!(ids(&preview["items"]), ["scratch"]);
    assert_eq!(ids(&preview["skipped"]), kept);

    let asked: Vec<&str> = ["scratch", "held", "gone"].into_iter().chain(kept).collect();
    let (response, ran) = served(
        app.post(url(&server, "/volumes/prunes"))
            .acting_as(&owner)
            .json(json!({ "ids": asked })),
        host.reply(),
    )
    .await;
    let result = response.assert_ok().json();
    assert_eq!(result["removed"], json!(["scratch"]));
    assert_eq!(result["skipped"].as_array().unwrap().len(), 6);
    assert_eq!(changes(&ran), ["volume rm scratch"]);

    for (name, code) in [
        ("shop_db", "managed_by_service"),
        (left_behind.as_str(), "managed_by_service"),
        ("openoxide-storage", "protected_resource"),
        ("openoxide_storage", "protected_resource"),
        ("held", "in_use"),
    ] {
        let request = app.delete(url(&server, &format!("/volumes/{name}"))).acting_as(&owner);
        refused(request, &host, code).await;
    }

    let audits = audits().await?;
    assert_eq!(audits[0].0, "server.docker_volumes_pruned");
    assert!(audits[0].1.contains("removed 1, skipped 6"));
    assert_eq!(audits.len(), 6);
    assert!(
        audits[1..]
            .iter()
            .all(|(action, detail)| action == "server.docker_volume_removed" && detail.contains("failed"))
    );

    Ok(())
}

#[laravel::test]
async fn images_are_removed_tag_by_tag_and_the_updaters_are_kept(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let [used, spare, managed, dangling] = [
        "sha256:aaaaaaaaaaaa1111",
        "sha256:bbbbbbbbbbbb2222",
        "sha256:cccccccccccc3333",
        "sha256:dddddddddddd4444",
    ];
    let host = Host {
        containers: vec![Holder {
            image: used,
            ..holder("stopped-web")
        }],
        images: vec![
            (used, "nginx", "alpine"),
            (spare, "app", "v1"),
            (spare, "app", "v2"),
            (spare, "app", "v2"),
            (managed, "openoxide-managed", "rollback-1.0"),
            (dangling, "<none>", "<none>"),
        ],
        ..Host::default()
    };

    let (response, _) = served(app.get(url(&server, "/images")).acting_as(&owner), host.reply()).await;
    let listed = response.assert_ok().json();
    let items = &listed["report"]["items"];
    assert_eq!(ids(items), [used, spare, managed, dangling]);
    assert_eq!(items[0]["used_by"], json!(["stopped-web"]));
    assert_eq!(items[1]["tags"], json!(["app:v1", "app:v2"]));
    assert_eq!(items[1]["size"], 10_000_000);
    assert_eq!(items[1]["created_at"], "2026-12-01T10:00:00+05:30");
    assert_eq!(items[2]["owner"], json!({ "kind": "system" }));
    assert!(!items[2]["locked"].is_null());

    let delete = |suffix: String| app.delete(url(&server, &suffix)).acting_as(&owner);
    refused(
        delete(format!("/images/{used}?reference=nginx:alpine")),
        &host,
        "in_use",
    )
    .await;
    refused(delete(format!("/images/{managed}")), &host, "protected_resource").await;
    // A tag of another image is not removed under this one's checks.
    let (response, ran) = served(
        delete(format!("/images/{spare}?reference=openoxide-managed:rollback-1.0")),
        host.reply(),
    )
    .await;
    response.assert_not_found();
    assert_eq!(changes(&ran), Vec::<String>::new());
    let (response, ran) = served(delete(format!("/images/{spare}?reference=app:v2")), host.reply()).await;
    response.assert_ok();
    assert_eq!(changes(&ran), ["image rm app:v2"]);

    let (response, ran) = served(
        app.post(url(&server, "/images/prunes"))
            .acting_as(&owner)
            .json(json!({ "ids": [used, spare, managed, dangling] })),
        host.reply(),
    )
    .await;
    response
        .assert_ok()
        .assert_json_path("removed", json!([spare, dangling]));
    assert_eq!(
        changes(&ran),
        [
            "image rm app:v1".to_string(),
            "image rm app:v2".to_string(),
            format!("image rm {dangling}"),
        ]
    );

    Ok(())
}

#[laravel::test]
async fn routing_networks_stay_and_so_does_anything_attached(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        containers: vec![
            Holder {
                network: "held",
                ..holder("stopped-db")
            },
            holder("openoxide-traefik"),
        ],
        networks: vec![
            "bridge",
            "openoxide",
            "openoxide-swarm",
            "openoxide-internal",
            "ingress",
            "docker_gwbridge",
            "held",
            "spare",
        ],
        ..Host::default()
    };

    let (response, _) = served(
        app.get(url(&server, "/networks/prunes")).acting_as(&owner),
        host.reply(),
    )
    .await;
    let preview = response.assert_ok().json();
    assert_eq!(ids(&preview["items"]), ["id-spare"]);
    assert_eq!(preview["skipped"].as_array().unwrap().len(), 6);

    let delete = |suffix: &str| app.delete(url(&server, suffix)).acting_as(&owner);
    refused(delete("/networks/id-openoxide"), &host, "protected_resource").await;
    refused(delete("/networks/bridge"), &host, "protected_resource").await;
    refused(delete("/networks/id-held"), &host, "in_use").await;
    refused(
        delete("/networks/id-openoxide-internal/connections/stopped-db"),
        &host,
        "protected_resource",
    )
    .await;
    refused(
        delete("/networks/id-spare/connections/openoxide-traefik"),
        &host,
        "protected_resource",
    )
    .await;

    let (response, ran) = served(delete("/networks/id-held/connections/stopped-db"), host.reply()).await;
    response.assert_ok();
    assert_eq!(changes(&ran), ["network disconnect held c0"]);
    let (response, ran) = served(
        app.post(url(&server, "/networks/id-spare/connections"))
            .acting_as(&owner)
            .json(json!({ "container": "stopped-db" })),
        host.reply(),
    )
    .await;
    response.assert_ok();
    assert_eq!(changes(&ran), ["network connect id-spare stopped-db"]);
    let (response, ran) = served(delete("/networks/id-spare"), host.reply()).await;
    response.assert_ok();
    assert_eq!(changes(&ran), ["network rm id-spare"]);

    let actions: Vec<String> = audits().await?.into_iter().map(|(action, _)| action).collect();
    assert_eq!(actions.len(), 8);
    assert_eq!(actions[7], "server.docker_network_removed");

    Ok(())
}

#[laravel::test]
async fn pulls_and_creates_reach_the_host_and_failures_are_recorded(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host::default();

    for (path, body, command) in [
        (
            "/images",
            json!({ "reference": "nginx:alpine", "platform": "linux/arm64" }),
            "image pull --platform linux/arm64 nginx:alpine",
        ),
        ("/volumes", json!({ "name": "data" }), "volume create data"),
        (
            "/networks",
            json!({ "name": "net", "driver": "bridge", "subnet": "10.9.0.0/24", "internal": true, "attachable": false }),
            "network create --driver bridge --subnet 10.9.0.0/24 --internal net",
        ),
    ] {
        let (response, ran) = served(app.post(url(&server, path)).acting_as(&owner).json(body), host.reply()).await;
        response.assert_ok();
        assert_eq!(changes(&ran), [command]);
    }

    let (response, _) = served(
        app.post(url(&server, "/images"))
            .acting_as(&owner)
            .json(json!({ "reference": "missing" })),
        |_| (false, "Error response from daemon: pull access denied".into()),
    )
    .await;
    response.assert_status(409).assert_json_path("code", "docker_refused");

    let audits = audits().await?;
    assert_eq!(audits.len(), 4);
    assert_eq!(audits[3].0, "server.docker_image_pulled");
    assert!(audits[3].1.contains("missing") && audits[3].1.contains("failed"));

    Ok(())
}

#[laravel::test]
async fn input_that_reads_as_a_flag_never_reaches_the_host(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;

    for path in [
        "/images/--force",
        "/images/abc?reference=-f",
        "/volumes/--all",
        "/networks/-f",
        "/networks/abc/connections/-f",
    ] {
        app.delete(url(&server, path))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }
    for (path, body) in [
        ("/images", json!({ "reference": "--all-tags" })),
        ("/volumes", json!({ "name": "-d" })),
        (
            "/networks",
            json!({ "name": "-d", "driver": "bridge", "internal": false, "attachable": false }),
        ),
        (
            "/networks",
            json!({ "name": "net", "driver": "bridge", "subnet": "--help", "internal": false, "attachable": false }),
        ),
        ("/networks/abc/connections", json!({ "container": "-f" })),
        ("/volumes/prunes", json!({ "ids": ["ok", "-f"] })),
    ] {
        app.post(url(&server, path))
            .acting_as(&owner)
            .json(body)
            .await
            .assert_status(422);
    }
    assert!(AgentCommand::query().get().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn containers_and_volumes_are_inspected_a_hundred_at_a_time(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        containers: (0..230).map(|index| holder(&format!("app-{index}"))).collect(),
        volumes: (0..150).map(|index| volume(&format!("vol-{index:03}"))).collect(),
        ..Host::default()
    };

    let (response, ran) = served(app.get(url(&server, "/volumes")).acting_as(&owner), host.reply()).await;

    let listed = response.assert_ok().json();
    assert_eq!(listed["report"]["items"].as_array().map(Vec::len), Some(150));
    let chunks = |kind: &str, prefix: &str| -> Vec<usize> {
        ran.iter()
            .filter(|args| args[0] == kind && args[1] == "inspect")
            .map(|args| args.iter().filter(|arg| arg.starts_with(prefix)).count())
            .collect()
    };
    assert_eq!(chunks("volume", "vol-"), [100, 50]);
    let containers: Vec<usize> = ran
        .iter()
        .filter(|args| args[0] == "container" && args[1] == "inspect")
        .map(|args| {
            args.iter()
                .filter(|arg| arg.strip_prefix('c').is_some_and(|rest| rest.parse::<usize>().is_ok()))
                .count()
        })
        .collect();
    assert_eq!(containers, [100, 100, 30]);

    Ok(())
}

#[laravel::test]
async fn a_cut_container_report_removes_nothing(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        volumes: vec![volume("data")],
        ..Host::default()
    };
    let whole = host.reply();

    let (response, ran) = served(
        app.post(url(&server, "/volumes/prunes"))
            .acting_as(&owner)
            .json(json!({ "ids": ["data"] })),
        |args| match (args[0].as_str(), args[1].as_str()) {
            ("container", "ls") => (true, "c0\n".into()),
            _ => whole(args),
        },
    )
    .await;

    response.assert_status(502);
    assert_eq!(changes(&ran), Vec::<String>::new());
    assert!(audits().await?[0].1.contains("failed"));

    Ok(())
}

#[laravel::test]
async fn a_deployment_or_a_running_cleanup_holds_a_prune_back(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let service = service_on(&owner, &server, "shop").await?;
    let mut deployment = create!(Deployment { service_id: service.id }).await?;
    update!(deployment {
        status: DeploymentStatus::Running,
    })
    .await?;

    for path in ["/images/prunes", "/networks/prunes"] {
        let request = app
            .post(url(&server, path))
            .acting_as(&owner)
            .json(json!({ "ids": ["a"] }));
        refused(request, &Host::default(), "busy").await;
    }
    let lock = cache::lock(&format!("servers.{}.cleanup", server.id), 1.minutes())?;
    assert!(lock.acquire().await?);
    let request = app
        .post(url(&server, "/volumes/prunes"))
        .acting_as(&owner)
        .json(json!({ "ids": ["a"] }));
    refused(request, &Host::default(), "busy").await;
    assert_eq!(audits().await?.len(), 3);

    Ok(())
}

#[laravel::test]
async fn volume_sizes_come_from_the_last_measurement(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let host = Host {
        volumes: vec![volume("data")],
        ..Host::default()
    };
    let usage = DockerUsage {
        volumes: [("data".to_string(), 42)].into(),
    };
    cache::put(&format!("servers.{}.docker.usage", server.id), usage, 1.minutes()).await?;

    let (response, ran) = served(app.get(url(&server, "/usage")).acting_as(&owner), host.reply()).await;
    response.assert_ok().assert_json_path("volumes.data", 42);
    assert!(ran.is_empty());

    let (response, _) = served(app.get(url(&server, "/volumes")).acting_as(&owner), host.reply()).await;
    response
        .assert_ok()
        .assert_json_path("report.items.0.size", 42)
        .assert_json_path("report.items.0.browsable", true);

    Ok(())
}

#[laravel::test]
async fn volume_sizes_are_measured_with_df(app: Application) -> laravel::Result<()> {
    let (owner, server) = scene().await?;
    let report = json!({
        "Images": [], "Containers": [], "BuildCache": [],
        "Volumes": [{ "Name": "data", "Size": "1.5kB" }, { "Name": "remote", "Size": "N/A" }],
    })
    .to_string();

    let (response, _) = served(app.get(url(&server, "/usage")).acting_as(&owner), |_| {
        (true, report.clone())
    })
    .await;

    response
        .assert_ok()
        .assert_json_path("volumes", json!({ "data": 1500 }));

    Ok(())
}
