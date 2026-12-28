//! The host terminal advertises colour and runs the login shell an SSH session would.

use host_runner::pty::{Pty, PtyEvent};
use os::env::locale::DEFAULT_LOCALE;
use std::path::Path;
use std::time::Duration;
use tokio::sync::mpsc;

async fn output(mut events: mpsc::Receiver<PtyEvent>) -> String {
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(PtyEvent::Output(data)) = events.recv().await {
            seen.extend(data);
        }
    })
    .await
    .expect("the shell did not exit");
    String::from_utf8_lossy(&seen).into_owned()
}

#[tokio::test]
async fn a_cleared_environment_still_advertises_colour() {
    let script = "env";
    let (_pty, events) = Pty::spawn("/bin/sh", &["-c".into(), script.into()], 80, 24).unwrap();
    let text = output(events).await;
    for line in ["TERM=xterm-256color", "COLORTERM=truecolor", "CLICOLOR=1"] {
        assert!(text.lines().any(|seen| seen == line), "{line}: {text}");
    }
    let inherited = std::env::var("LANG").unwrap_or_default().to_ascii_lowercase();
    if !inherited.ends_with("utf-8") && !inherited.ends_with("utf8") {
        assert!(text.contains(&format!("LANG={DEFAULT_LOCALE}")), "{text}");
    }
}

#[tokio::test]
async fn bash_is_an_interactive_login_shell() {
    let (pty, events) = Pty::login_shell(Path::new("/bin/bash"), 200, 24).unwrap();
    // Arithmetic keeps the echoed command line from matching the markers.
    let script = "shopt -q login_shell && echo login-$((1+1)); [[ $- == *i* ]] && echo interactive-$((1+1)); \
                  echo \"shell-$((1+1))=$SHELL\"; [ \"$PWD\" -ef \"$HOME\" ] && echo home-$((1+1)); exit\n";
    pty.write(script.into()).await.unwrap();
    let text = output(events).await;
    for marker in ["login-2", "interactive-2", "shell-2=/bin/bash", "home-2"] {
        assert!(text.contains(marker), "{marker}: {text}");
    }
}

#[tokio::test]
async fn the_sh_fallback_is_a_working_login_shell() {
    let (pty, events) = Pty::login_shell(Path::new("/bin/sh"), 200, 24).unwrap();
    pty.write("echo \"term-$((1+1))=$TERM\"; exit\n".into()).await.unwrap();
    let text = output(events).await;
    assert!(text.contains("term-2=xterm-256color"), "{text}");
}
