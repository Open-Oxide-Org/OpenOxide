use super::*;

#[test]
fn only_a_relayed_link_is_bypassed_for_the_upload() {
    let relay = "https://relay.example.com".parse().unwrap();

    assert!(is_relayed(&LinkPath::Relay(relay)));
    assert!(!is_relayed(&LinkPath::Direct("203.0.113.7:4433".parse().unwrap())));
}

#[test]
fn a_lost_upload_falls_back_to_ssh_and_a_refusal_does_not() {
    assert!(lost_in_transit(&Status::unavailable("the host link failed")));
    assert!(lost_in_transit(&Status::deadline_exceeded("the upload timed out")));
    assert!(!lost_in_transit(&Status::aborted("an update is already running")));
    assert!(!lost_in_transit(&Status::invalid_argument("sha256 is required")));
}
