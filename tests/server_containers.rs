//! The container list of one server, answered by a fake agent. No Docker runs.

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User};
use app::services::log_files::{self, LogKind};
use laravel::model::{create, update};
use laravel::testing::prelude::*;

const CONTAINERS: usize = 230;

/// Lists `CONTAINERS` containers and inspects whichever of them a command names, returning how
/// many each inspect asked for.
async fn answer_docker(inspected: &mut Vec<usize>) -> laravel::Result<()> {
    loop {
        let pending = AgentCommand::query()
            .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
            .get()
            .await?;
        for mut command in pending {
            let named: Vec<usize> = (0..CONTAINERS)
                .filter(|id| command.payload.contains(&format!("\"cid{id:03}\"")))
                .collect();
            let output: String = if named.is_empty() {
                (0..CONTAINERS).map(|id| format!("cid{id:03}\n")).collect()
            } else {
                inspected.push(named.len());
                named
                    .iter()
                    .map(|id| format!("/openoxide-svc-{id}|||exited|2026-12-07T10:00:00Z|0\n"))
                    .collect()
            };
            let log_path = LogKind::AgentCommand.path(command.id);
            log_files::write(&log_path, &output).await?;
            update!(command {
                status: AgentCommandStatus::Succeeded,
                exit_code: Some(0),
                log_path: Some(log_path.as_str()),
                finished_at: Some(laravel::now()),
            })
            .await?;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[laravel::test]
async fn many_containers_are_inspected_a_hundred_at_a_time(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let mut server = create!(Server {
        user_id: owner.id,
        name: "busy-node",
        host: "10.0.0.14",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
    })
    .await?;

    let mut inspected = Vec::new();
    let url = format!("/servers/{}/containers", server.id);
    let response = tokio::select! {
        response = app.get(url).acting_as(&owner) => response,
        stopped = answer_docker(&mut inspected) => panic!("the fake agent stopped: {stopped:?}"),
    };

    let listed = response.assert_ok().json();
    assert_eq!(listed["containers"].as_array().map(Vec::len), Some(CONTAINERS));
    assert_eq!(inspected, [100, 100, 30]);
    Ok(())
}
