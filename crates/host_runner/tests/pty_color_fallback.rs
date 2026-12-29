//! `ls` and the prompt are coloured whatever the account's rc files do, without editing them.

use agent_proto::rpc::TerminalEnv;
use host_runner::pty::{Pty, PtyEvent};
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

/// What `root` gets on a stock server: a plain prompt and no colour aliases.
const PLAIN_RC: &str = "unalias -a\nPS1='${debian_chroot:+($debian_chroot)}\\u@\\h:\\w\\$ '\n";
const GREEN: &str = "\x1b[01;32m";
const DIRECTORY_BLUE: &str = "\x1b[01;34mcolored-dir";

async fn session(rc: &str, script: &str) -> (String, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join(".bashrc"), rc).unwrap();
    std::fs::write(home.path().join(".profile"), ". \"$HOME/.bashrc\"\n").unwrap();
    std::fs::create_dir(home.path().join("colored-dir")).unwrap();
    let (pty, events) =
        Pty::login_shell_in(Path::new("/bin/bash"), home.path(), 200, 24, &TerminalEnv::default()).unwrap();
    // Typed only after the first prompt, as a person would.
    let mut events = events;
    let mut seen = Vec::new();
    until(&mut events, &mut seen, "$").await;
    pty.write(format!("{script}; exit\n").into_bytes()).await.unwrap();
    until(&mut events, &mut seen, "\nlogout").await;
    (String::from_utf8_lossy(&seen).into_owned(), home)
}

async fn until(events: &mut mpsc::Receiver<PtyEvent>, seen: &mut Vec<u8>, marker: &str) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !String::from_utf8_lossy(seen).contains(marker) {
            match events.recv().await {
                Some(PtyEvent::Output(data)) => seen.extend(data),
                _ => break,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no {marker}: {}", String::from_utf8_lossy(seen)));
}

#[tokio::test]
async fn a_plain_stock_shell_gets_a_coloured_prompt_and_ls() {
    let (text, home) = session(PLAIN_RC, "ls").await;
    assert!(text.contains(GREEN), "prompt: {text:?}");
    assert!(text.contains(DIRECTORY_BLUE), "ls: {text:?}");
    assert_eq!(std::fs::read_to_string(home.path().join(".bashrc")).unwrap(), PLAIN_RC);
}

#[tokio::test]
async fn a_users_own_prompt_and_ls_stay() {
    let rc = "unalias -a\nPS1='mine$ '\nalias ls='ls --color=never'\n";
    let (text, _home) = session(
        rc,
        "ls; echo \"inherited=$(printenv PROMPT_COMMAND | grep -c openoxide)\"",
    )
    .await;
    assert!(text.contains("mine$ "), "{text:?}");
    assert!(!text.contains(GREEN) && !text.contains(DIRECTORY_BLUE), "{text:?}");
    assert!(text.contains("inherited=0"), "{text:?}");
}
