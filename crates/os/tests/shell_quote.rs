use std::process::Command;

use oxos::exec::script::shell_single_quote;

#[test]
fn sh_reads_every_quoted_word_back_unchanged() {
    for word in [
        "",
        "plain",
        "two words",
        "a'b",
        "a\"b",
        "'; rm -rf /",
        "$(id) `id` ${HOME}",
        r"a\n\\b",
        r#"it's "$HOME" \ !"#,
        "line\nbreak\ttab",
        "*?[a]{b,c} ~ # ; | & < > ^",
        "नमस्ते",
    ] {
        let quoted = shell_single_quote(word);
        let output = Command::new("sh")
            .args(["-c", &format!("printf %s {quoted}")])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), word, "{quoted}");
    }
}

#[test]
fn a_bare_word_is_still_quoted_and_nul_is_dropped() {
    assert_eq!(shell_single_quote("ping"), "'ping'");
    assert_eq!(shell_single_quote("a\0b"), "'ab'");
}
