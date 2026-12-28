//! The SSH terminal's locale against a real `sshd`, with and without `AcceptEnv LANG`. Skipped
//! where there is none.

use std::time::Duration;

use oxos::exec::{SshAuth, SshHostKey};
use oxos::ssh::{RusshTerminal, capture_host_key, connect_russh};

#[path = "common/sshd.rs"]
mod sshd;

const TIMEOUT: Duration = Duration::from_secs(10);
const PRINT: &str = "printf 'lang=[%s]\\n' \"$LANG\"";

/// What the terminal reports as `LANG`, either from `command` or typed into the login shell.
async fn lang(options: &[&str], command: Option<&str>) -> String {
    let dir = tempfile::tempdir().unwrap();
    let (_sshd, port) = sshd::start(dir.path(), &["ed25519"], options).await;
    let host_key = capture_host_key("127.0.0.1", port, TIMEOUT).await.unwrap();
    let pinned = SshHostKey::PinnedSha256(host_key.fingerprint);
    let auth = SshAuth::KeyFile(dir.path().join("ed25519"));
    let user = std::env::var("USER").unwrap();
    let session = connect_russh("127.0.0.1", port, &user, &auth, &pinned, TIMEOUT)
        .await
        .unwrap();
    let terminal = RusshTerminal::connect(&session, 80, 24, command).await.unwrap();
    if command.is_none() {
        terminal.write(b"printenv LANG | sed 's/.*/lang=[&]/'\n").await.unwrap();
    }
    let mut seen = String::new();
    loop {
        if let Some(value) = seen
            .split("lang=[")
            .skip(1)
            .filter_map(|rest| rest.split_once(']').map(|(value, _)| value))
            .find(|value| !value.contains(['%', '&']))
        {
            return value.to_string();
        }
        let chunk = tokio::time::timeout(TIMEOUT, terminal.read_next())
            .await
            .unwrap_or_else(|_| panic!("no LANG in {seen:?}"))
            .unwrap_or_else(|| panic!("terminal closed: {seen:?}"));
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
}

#[tokio::test]
async fn the_terminal_has_a_utf8_locale_whether_or_not_sshd_accepts_lang() {
    if !sshd::installed() {
        return;
    }
    for command in [Some(PRINT), None] {
        assert_eq!(lang(&["AcceptEnv=LANG"], command).await, "C.UTF-8", "{command:?}");
        // Refused, the session keeps whatever this account's own startup files choose.
        let refused = lang(&[], command).await;
        assert!(refused.ends_with("UTF-8"), "{command:?}: {refused}");
    }
}

#[tokio::test]
async fn a_locale_the_server_sets_is_not_replaced() {
    if !sshd::installed() {
        return;
    }
    for command in [Some(PRINT), None] {
        assert_eq!(
            lang(&["SetEnv=LANG=en_US.UTF-8"], command).await,
            "en_US.UTF-8",
            "{command:?}"
        );
    }
}
