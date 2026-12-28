//! The host's own terminal starts with a UTF-8 locale although its environment is cleared.

use host_runner::pty::{Pty, PtyEvent};
use std::time::Duration;

#[tokio::test]
async fn the_host_terminal_has_a_utf8_locale_and_keeps_its_term() {
    let script = "printf 'term=%s ctype=%s\\n' \"$TERM\" \"${LC_ALL:-${LC_CTYPE:-$LANG}}\"";
    let (_pty, mut events) = Pty::spawn("/bin/sh", &["-c".into(), script.into()], 80, 24).unwrap();
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(PtyEvent::Output(data)) = events.recv().await {
            seen.extend(data);
        }
    })
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&seen).to_ascii_lowercase();
    assert!(text.contains("term=xterm-256color"), "{text}");
    assert!(
        text.trim_end().ends_with("utf-8") || text.trim_end().ends_with("utf8"),
        "{text}"
    );
}
