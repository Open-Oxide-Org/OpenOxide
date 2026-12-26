//! The proxy file editor, against a host that records the programs it is asked to run.

use app::models::{AgentCommand, AgentCommandStatus, AgentStatus, Server, User};
use app::services::log_files::{self, LogKind};
use app::services::proxy;
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::Value;

const FILE: &str = "/var/lib/openoxide/traefik/dynamic/site.yml";

async fn agent_server() -> laravel::Result<Server> {
    let user = create!(User {
        name: "Files",
        email: "files@example.com",
        password: "password123",
    })
    .await?;
    let mut server = create!(Server {
        user_id: user.id,
        name: "files",
        host: "10.0.0.3",
    })
    .await?;
    update!(server {
        agent_status: AgentStatus::Connected,
        last_heartbeat_at: Some(laravel::now()),
        agent_arch: Some("x86_64"),
    })
    .await?;
    Server::find_or_fail(server.id).await
}

/// Answers every command the panel sends and returns each as `[program, args...]`.
/// An answer starting with `!` is a command that failed.
async fn host<T>(
    work: impl Future<Output = T>,
    respond: fn(&str) -> &'static str,
) -> laravel::Result<(T, Vec<Vec<String>>)> {
    let answer = async {
        loop {
            let pending = AgentCommand::query()
                .filter(AgentCommand::status.eq(AgentCommandStatus::Pending))
                .get()
                .await?;
            for mut command in pending {
                let answer = respond(&command.payload);
                let (status, code, output) = match answer.strip_prefix('!') {
                    Some(failure) => (AgentCommandStatus::Failed, 1, failure),
                    None => (AgentCommandStatus::Succeeded, 0, answer),
                };
                let log_path = LogKind::AgentCommand.path(command.id);
                log_files::write(&log_path, output).await?;
                update!(command {
                    status: status,
                    exit_code: Some(code),
                    log_path: Some(log_path.as_str()),
                    finished_at: Some(laravel::now()),
                })
                .await?;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        #[allow(unreachable_code)]
        Ok::<(), laravel::Error>(())
    };
    let result = tokio::select! {
        result = work => result,
        stopped = answer => {
            stopped?;
            unreachable!()
        }
    };
    let commands = AgentCommand::query().order_by(AgentCommand::id.asc()).get().await?;
    Ok((result, commands.iter().map(|command| argv(&command.payload)).collect()))
}

fn argv(payload: &str) -> Vec<String> {
    let value: Value = serde_json::from_str(payload).expect("an exec payload");
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let mut argv = vec![text(&value["program"])];
    argv.extend(value["args"].as_array().into_iter().flatten().map(text));
    argv
}

fn missing(payload: &str) -> &'static str {
    if payload.contains(r#""test""#) { "!" } else { "" }
}

fn existing(_payload: &str) -> &'static str {
    "old: true\n"
}

fn programs(commands: &[Vec<String>]) -> Vec<&str> {
    commands.iter().map(|argv| argv[0].as_str()).collect()
}

#[laravel::test]
async fn a_new_file_is_staged_and_renamed_over_the_target(_app: Application) -> laravel::Result<()> {
    let server = agent_server().await?;

    let (result, commands) = host(
        proxy::write_file(&server, "dynamic/site.yml", "a: 1", false, false),
        missing,
    )
    .await?;
    result.unwrap();

    assert_eq!(&programs(&commands)[..3], ["mkdir", "test", "tee"], "{commands:#?}");
    assert_eq!(commands[0], ["mkdir", "-p", "/var/lib/openoxide/traefik/dynamic"]);
    let staged = format!("{FILE}.tmp");
    assert_eq!(commands[2], ["tee", staged.as_str()]);
    let rename = commands.last().unwrap();
    assert!(
        rename.ends_with(&["-f".into(), staged.clone(), FILE.into()]),
        "{rename:?}"
    );
    Ok(())
}

#[laravel::test]
async fn an_existing_file_is_backed_up_before_it_is_replaced(_app: Application) -> laravel::Result<()> {
    let server = agent_server().await?;

    let (result, commands) = host(
        proxy::write_file(&server, "dynamic/site.yml", "a: 1", false, false),
        existing,
    )
    .await?;
    result.unwrap();

    let backup = format!("{FILE}.bak");
    let copied = commands
        .iter()
        .position(|argv| argv[0] == "docker" && argv.ends_with(&["-p".into(), FILE.into(), backup.clone()]))
        .unwrap_or_else(|| panic!("no backup in {commands:#?}"));
    let renamed = commands
        .iter()
        .position(|argv| argv.iter().any(|arg| arg == "mv"))
        .expect("renamed");
    assert!(copied < renamed, "{commands:#?}");
    Ok(())
}

#[laravel::test]
async fn folders_are_made_and_files_removed_on_the_host(_app: Application) -> laravel::Result<()> {
    let server = agent_server().await?;

    let (made, commands) = host(proxy::create_directory(&server, "dynamic/extra"), missing).await?;
    made.unwrap();
    assert_eq!(
        commands.last().unwrap(),
        &["mkdir", "-p", "/var/lib/openoxide/traefik/dynamic/extra"]
    );

    let (deleted, commands) = host(proxy::delete_file(&server, "dynamic/site.yml"), existing).await?;
    deleted.unwrap();
    let remove = commands.last().unwrap();
    assert!(remove.ends_with(&["-f".into(), FILE.into()]), "{remove:?}");
    assert!(remove.iter().any(|arg| arg == "rm"), "{remove:?}");
    Ok(())
}
