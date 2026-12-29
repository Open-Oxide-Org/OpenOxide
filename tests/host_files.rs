//! File work on a linked server goes through the host's own calls: no SSH key and no Docker here,
//! so nothing else could answer.

mod support;

use agent_proto::rpc::HostFileOp;
use app::models::{Server, ServerTransport, User};
use app::services::proxy;
use app::services::server::executor::ServerExecutor;
use app::services::server::host_files;
use laravel::model::create;
use laravel::testing::prelude::*;
use support::{panel_listener, spawn_host_rooted, wait_until_live};

async fn linked(root: std::path::PathBuf) -> laravel::Result<(Server, support::Host)> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "edge-1",
        host: "203.0.113.9",
        transport: ServerTransport::Agent,
    })
    .await?;
    let host = spawn_host_rooted(panel_listener().await, server.id, "files-1", root).await;
    Ok((wait_until_live(server.id).await, host))
}

#[laravel::test]
async fn files_are_changed_and_read_back_through_the_host(_app: Application) -> laravel::Result<()> {
    let dir = std::env::temp_dir().join(format!("openoxide-files-{}", laravel::str::random(12)));
    std::fs::create_dir_all(&dir).unwrap();
    let (server, _host) = linked(dir.clone()).await?;
    let executor = ServerExecutor::new(&server).unwrap();
    let root = dir.to_str().unwrap();

    let ops = vec![HostFileOp::Write {
        path: "composer.json".into(),
        content: "{}".into(),
        mode: 0o644,
        backup: false,
        create_only: false,
    }];
    host_files::apply(&executor, root, ops).await.unwrap().unwrap();

    let reads = vec![
        host_files::whole("composer.json", 16),
        host_files::whole("package.json", 16),
    ];
    let content = host_files::read(&executor, root, reads).await.unwrap().unwrap();
    let found: Vec<_> = content.entries().map(|(info, bytes)| (info.found, bytes)).collect();
    assert_eq!(found, [(true, b"{}".as_slice()), (false, b"".as_slice())]);

    // Outside the agent's roots the caller keeps its own way of doing it.
    let elsewhere = vec![host_files::whole("hostname", 16)];
    assert!(host_files::read(&executor, "/etc", elsewhere).await.is_none());

    std::fs::remove_dir_all(dir).unwrap();
    Ok(())
}

#[laravel::test]
async fn the_proxy_reads_its_files_without_a_container(_app: Application) -> laravel::Result<()> {
    let (server, _host) = linked("/var/lib/openoxide".into()).await?;
    let missing = format!("dynamic/{}.yml", laravel::str::random(16).to_ascii_lowercase());

    let error = proxy::read_file(&server, &missing).await.unwrap_err();
    assert_eq!(error, format!("{missing} does not exist."));
    Ok(())
}
