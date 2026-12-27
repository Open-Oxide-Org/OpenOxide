//! Swarm values: their wire spelling, which stored snapshots depend on, and their parsing.

use oxos::docker::TaskSummary;
use oxos::docker::core::types::{
    LocalNodeState, NodeState, Reachability, UnlockKey, UpdateState, advertise_addr, join_target,
};

#[test]
fn states_keep_their_lowercase_spelling() {
    for (state, word) in [
        (NodeState::Ready, "ready"),
        (NodeState::Down, "down"),
        (NodeState::Disconnected, "disconnected"),
        (NodeState::Unknown, "unknown"),
    ] {
        assert_eq!(serde_json::to_value(state).unwrap(), word);
        assert_eq!(serde_json::from_value::<NodeState>(word.into()).unwrap(), state);
        assert_eq!(word.parse(), Ok(state));
    }
    assert_eq!("locked".parse(), Ok(LocalNodeState::Locked));
    assert_eq!(LocalNodeState::Inactive.to_string(), "inactive");
    assert_eq!("reachable".parse(), Ok(Reachability::Reachable));
}

#[test]
fn an_unknown_update_state_is_kept() {
    assert_eq!(UpdateState::parse("rollback_completed"), UpdateState::RollbackCompleted);
    assert_eq!(UpdateState::parse("verifying"), UpdateState::Other("verifying".into()));
}

#[test]
fn a_task_names_its_service() {
    let task = |name: &str| TaskSummary {
        name: name.into(),
        ..TaskSummary::default()
    };
    assert_eq!(task("web_app.1").service_name(), Some("web_app"));
    assert_eq!(task("my.api.node1").service_name(), Some("my.api"));
    assert_eq!(task("web").service_name(), None);
}

#[test]
fn addresses_are_advertised_and_joined_on_the_manager_port() {
    assert_eq!(
        advertise_addr("node.example.com", Some("203.0.113.10")).as_deref(),
        Some("203.0.113.10")
    );
    assert_eq!(advertise_addr("127.0.0.1", None), None);
    assert_eq!(join_target("fd00::5"), "[fd00::5]:2377");
}

#[test]
fn an_unlock_key_is_never_printed() {
    let key = UnlockKey::parse("SWMKEY-1-abc+def\n").unwrap();
    assert_eq!(key.expose(), "SWMKEY-1-abc+def");
    assert_eq!(format!("{key:?}"), "UnlockKey(..)");
    assert!(UnlockKey::parse("--rotate").is_err());
}
