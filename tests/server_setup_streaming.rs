use std::time::Duration;

use app::jobs::setup_server::{SetupOutput, save_output};
use app::models::{Server, ServerSetup, ServerSetupStatus, User};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use os::exec::ExecStreamEvent;

fn stdout(text: &str) -> ExecStreamEvent {
    ExecStreamEvent::Stdout(text.into())
}

#[test]
fn stderr_arriving_mid_line_does_not_split_a_stdout_line() {
    let mut output = SetupOutput::default();
    output.push(stdout("==> Installing Doc"));
    output.push(ExecStreamEvent::Stderr(b"a warning\n".to_vec()));
    output.push(stdout("ker...\nhalf"));

    assert_eq!(output.text, "a warning\n==> Installing Docker...\n");
    assert_eq!(output.finish(), "a warning\n==> Installing Docker...\nhalf\n");
}

#[test]
fn a_character_split_across_chunks_stays_whole() {
    let bytes = "✓ done\n".as_bytes();
    let mut output = SetupOutput::default();
    output.push(ExecStreamEvent::Stdout(bytes[..1].to_vec()));
    output.push(ExecStreamEvent::Stdout(bytes[1..].to_vec()));

    assert_eq!(output.text, "✓ done\n");
}

#[laravel::test]
async fn a_stream_opened_mid_run_replays_from_the_first_line_without_repeating_any(
    app: Application,
) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let server = create!(Server {
        user_id: owner.id,
        name: "vps",
        host: "203.0.113.20",
    })
    .await?;
    let mut setup = create!(ServerSetup {
        server_id: server.id,
        user_id: owner.id,
        status: ServerSetupStatus::Running,
    })
    .await?;
    save_output(&mut setup, "line 0\nline 1\n").await?;

    let url = format!("/servers/{}/setup/stream?setup={}", server.id, setup.id);
    let watch = async { app.get(&url).acting_as(&owner).await };
    let run = async {
        tokio::time::sleep(Duration::from_millis(900)).await;
        save_output(&mut setup, "line 0\nline 1\nline 2\n").await?;
        update!(setup {
            status: ServerSetupStatus::Succeeded,
        })
        .await?;
        Ok::<_, laravel::Error>(())
    };
    let (response, written) = tokio::join!(watch, run);
    written?;

    let body = response.text();
    let chunks: Vec<&str> = body.lines().filter(|line| line.contains("\"text\"")).collect();
    assert_eq!(chunks.len(), 2, "{body}");
    assert!(chunks[0].contains(r#""text":"line 0\nline 1\n""#), "{body}");
    assert!(chunks[1].contains(r#""text":"line 2\n""#), "{body}");
    // Each change of status is announced, so the page's run list is read when it matters.
    assert_eq!(body.matches("event: status").count(), 2, "{body}");

    Ok(())
}
