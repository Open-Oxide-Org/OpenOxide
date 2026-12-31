//! What of a command is allowed into a `host_op` log line.

use agent_proto::trace::{program_name, short_id};

#[test]
fn only_the_first_word_of_a_program_is_logged() {
    assert_eq!(program_name("docker login -p s3cret"), Some("docker"));
    assert_eq!(program_name("TOKEN=s3cret deploy"), None);
    assert_eq!(program_name(""), None);
}

#[test]
fn a_call_is_named_by_the_start_of_its_command_id() {
    assert_eq!(short_id("k3Jx9QaZ-and-the-rest"), "k3Jx9QaZ");
    assert_eq!(short_id("short"), "short");
}

#[test]
fn a_mailbox_command_has_the_same_name_on_both_ends() {
    let (panel, host) = ("42", "42:2026-01-02 03:04:05 UTC");
    assert_eq!(short_id(panel), short_id(host));
}
