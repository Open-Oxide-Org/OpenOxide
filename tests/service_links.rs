use app::models::{DeployMode, Environment, Project, Server, Service, ServiceKind, User};
use app::services::topology::project_edges;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

struct Stack {
    user: User,
    project: Project,
    environment: Environment,
    server: Server,
}

async fn stack() -> laravel::Result<Stack> {
    let user = create!(User {
        name: "Owner",
        email: "links@example.com",
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "edge",
        slug: "edge",
    })
    .await?;
    let environment = create!(Environment {
        project_id: project.id,
        name: "production",
    })
    .await?;
    let server = create!(Server {
        user_id: user.id,
        name: "one",
        host: "10.0.0.1",
    })
    .await?;
    Ok(Stack {
        user,
        project,
        environment,
        server,
    })
}

impl Stack {
    async fn service(&self, name: &str, kind: ServiceKind, db_kind: Option<&str>) -> laravel::Result<Service> {
        let service = create!(Service {
            project_id: self.project.id,
            environment_id: Some(self.environment.id),
            server_id: Some(self.server.id),
            name: name,
            kind: kind,
            db_kind: db_kind,
            port: 3000,
            sqld_node: "primary",
        })
        .await?;
        Service::find_or_fail(service.id).await
    }

    /// `(source, target, variable)` of every wire the project draws.
    async fn wires(&self) -> laravel::Result<Vec<(u64, u64, String)>> {
        let services = self.project.services().get().await?;
        let servers = [Server::find_or_fail(self.server.id).await?];
        let edges = project_edges(&services, &servers, std::slice::from_ref(&self.environment)).await?;
        let mut wires: Vec<_> = edges
            .into_iter()
            .map(|edge| (edge.source_service_id, edge.target_service_id, edge.env_key))
            .collect();
        wires.sort();
        Ok(wires)
    }
}

async fn env_of(service: &Service) -> laravel::Result<String> {
    Ok(Service::find_or_fail(service.id)
        .await?
        .env_vars_encrypted
        .map(|vars| vars.to_string())
        .unwrap_or_default())
}

#[laravel::test]
async fn a_replica_is_wired_to_the_primary_named_in_its_settings(_app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let primary = stack.service("main-db", ServiceKind::Database, Some("libsql")).await?;
    let mut replica = stack.service("copy-db", ServiceKind::Database, Some("libsql")).await?;
    assert!(stack.wires().await?.is_empty());

    let url = format!("http://openoxide-svc-{}:5001", primary.id);
    update!(replica {
        sqld_node: "replica",
        sqld_primary_url: Some(url.as_str()),
    })
    .await?;

    assert_eq!(
        stack.wires().await?,
        vec![(replica.id, primary.id, "SQLD_PRIMARY_URL".to_string())]
    );
    Ok(())
}

#[laravel::test]
async fn libsql_urls_and_a_published_grpc_port_are_wired(_app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let mut database = stack.service("edge-db", ServiceKind::Database, Some("libsql")).await?;
    let mut app = stack.service("web", ServiceKind::App, None).await?;
    update!(database {
        external_grpc_port: Some(15001)
    })
    .await?;
    let env = format!(
        "LIBSQL_URL=libsql://edge-db:8080\nTURSO_DATABASE_URL=http://openoxide-svc-{}:8080\n\
         SQLD_PRIMARY_URL=grpc://10.0.0.1:15001\nSQLD_HTTP_LISTEN_ADDR=0.0.0.0:8080",
        database.id
    );
    update!(app {
        env_vars_encrypted: Some(env.as_str())
    })
    .await?;

    let keys: Vec<_> = stack.wires().await?.into_iter().map(|(_, _, key)| key).collect();
    assert_eq!(keys, ["LIBSQL_URL", "SQLD_PRIMARY_URL", "TURSO_DATABASE_URL"]);
    Ok(())
}

#[laravel::test]
async fn linking_an_app_adds_the_database_url_and_draws_the_wire(app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let mut web = stack.service("web", ServiceKind::App, None).await?;
    let mut database = stack
        .service("main-db", ServiceKind::Database, Some("postgres"))
        .await?;
    update!(database {
        db_password_encrypted: Some("p@ss"),
        db_name: Some("shop"),
    })
    .await?;
    update!(web {
        env_vars_encrypted: Some("MODE=live\n")
    })
    .await?;

    app.post(format!("/services/{}/links", web.id))
        .acting_as(&stack.user)
        .json(serde_json::json!({ "target_service_id": database.id, "env_key": "DATABASE_URL" }))
        .await
        .assert_redirect();

    assert_eq!(
        env_of(&web).await?,
        format!(
            "MODE=live\nDATABASE_URL=postgresql://postgres:p%40ss@openoxide-svc-{}:5432/shop",
            database.id
        )
    );
    assert_eq!(
        stack.wires().await?,
        vec![(web.id, database.id, "DATABASE_URL".to_string())]
    );
    Ok(())
}

#[laravel::test]
async fn linking_never_replaces_a_variable(app: Application) -> laravel::Result<()> {
    let mut stack = stack().await?;
    let mut web = stack.service("web", ServiceKind::App, None).await?;
    let database = stack.service("cache", ServiceKind::Database, Some("redis")).await?;
    update!(web {
        env_vars_encrypted: Some("REDIS_URL=redis://elsewhere:6379")
    })
    .await?;
    update!(stack.environment {
        env_vars_encrypted: Some("SHARED_URL=http://shared")
    })
    .await?;

    for key in ["REDIS_URL", "SHARED_URL", "1BAD", "A=B"] {
        app.post(format!("/services/{}/links", web.id))
            .acting_as(&stack.user)
            .json(serde_json::json!({ "target_service_id": database.id, "env_key": key }))
            .await
            .assert_status(422);
    }
    assert_eq!(env_of(&web).await?, "REDIS_URL=redis://elsewhere:6379");
    Ok(())
}

#[laravel::test]
async fn linking_two_libsql_databases_makes_a_replica_once(app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let primary = stack.service("main-db", ServiceKind::Database, Some("libsql")).await?;
    let replica = stack.service("copy-db", ServiceKind::Database, Some("libsql")).await?;
    let other = stack.service("other-db", ServiceKind::Database, Some("libsql")).await?;
    let link = |source: u64, target: u64| {
        app.post(format!("/services/{source}/links"))
            .acting_as(&stack.user)
            .json(serde_json::json!({ "target_service_id": target }))
    };

    link(replica.id, primary.id).await.assert_redirect();
    let saved = Service::find_or_fail(replica.id).await?;
    assert_eq!(saved.sqld_node, "replica");
    assert_eq!(
        saved.sqld_primary_url,
        Some(format!("http://openoxide-svc-{}:5001", primary.id))
    );

    // Already following, a replica as the target, and a primary that has a follower of its own.
    link(replica.id, other.id).await.assert_status(422);
    link(other.id, replica.id).await.assert_status(422);
    link(primary.id, other.id).await.assert_status(422);
    Ok(())
}

#[laravel::test]
async fn only_the_owner_links_services_and_only_within_one_project(app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let web = stack.service("web", ServiceKind::App, None).await?;
    let database = stack.service("cache", ServiceKind::Database, Some("redis")).await?;
    let stranger = create!(User {
        name: "Other",
        email: "stranger@example.com",
        password: "password123",
    })
    .await?;

    app.post(format!("/services/{}/links", web.id))
        .acting_as(&stranger)
        .json(serde_json::json!({ "target_service_id": database.id, "env_key": "REDIS_URL" }))
        .await
        .assert_forbidden();
    app.post(format!("/services/{}/links", web.id))
        .acting_as(&stack.user)
        .json(serde_json::json!({ "target_service_id": web.id, "env_key": "SELF_URL" }))
        .await
        .assert_status(422);
    assert_eq!(env_of(&web).await?, "");
    Ok(())
}

#[laravel::test]
async fn swarm_services_of_one_cluster_link_across_servers(app: Application) -> laravel::Result<()> {
    let stack = stack().await?;
    let mut manager = Server::find_or_fail(stack.server.id).await?;
    update!(manager {
        swarm_cluster_id: Some("cluster-a"),
    })
    .await?;
    let mut worker = create!(Server {
        user_id: stack.user.id,
        name: "two",
        host: "10.0.0.2",
    })
    .await?;
    update!(worker {
        swarm_cluster_id: Some("cluster-a"),
    })
    .await?;
    let mut web = stack.service("web", ServiceKind::App, None).await?;
    let mut api = stack.service("api", ServiceKind::App, None).await?;
    update!(web {
        deploy_mode: DeployMode::Swarm
    })
    .await?;
    update!(api {
        server_id: Some(worker.id)
    })
    .await?;
    let api_id = api.id;
    let link = |key: &str| {
        app.post(format!("/services/{}/links", web.id))
            .acting_as(&stack.user)
            .json(serde_json::json!({ "target_service_id": api_id, "env_key": key }))
    };

    // A standalone container on another server is not on the overlay.
    link("API_URL").await.assert_status(422);

    update!(api {
        deploy_mode: DeployMode::Swarm
    })
    .await?;
    update!(worker {
        swarm_cluster_id: Some("cluster-b")
    })
    .await?;
    link("API_URL").await.assert_status(422);

    update!(worker {
        swarm_cluster_id: Some("cluster-a")
    })
    .await?;
    update!(api {
        swarm_settings: Some(r#"{"detach_default_network":true}"#)
    })
    .await?;
    link("API_URL").await.assert_status(422);

    update!(api {
        swarm_settings: None::<&str>
    })
    .await?;
    link("API_URL").await.assert_redirect();
    assert_eq!(
        env_of(&web).await?,
        format!("API_URL=http://openoxide-svc-{}:3000", api.id)
    );
    Ok(())
}
