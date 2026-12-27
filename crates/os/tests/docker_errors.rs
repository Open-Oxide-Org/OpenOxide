//! The wording of Docker and SwarmKit failures, as their sources spell it.

use oxos::docker::error::{
    DockerErrorKind, DockerObject, is_already_exists, is_missing, is_quorum_loss, manager_unreachable,
    message_is_missing,
};
use oxos::exec::ExecError;

const LOST_QUORUM: &str = "Error response from daemon: rpc error: code = Unknown desc = The swarm does not have a leader. It's possible that too few managers are online. Make sure more than half of the managers are online.";
const NO_LEADER: &str = "Error response from daemon: rpc error: code = Unknown desc = raft: no elected cluster leader";
const AT_RISK: [&str; 3] = [
    "raft: member cannot be removed, because removing it may result in loss of quorum",
    "rpc error: code = FailedPrecondition desc = can't remove member from the raft: this would result in a loss of quorum",
    "You are attempting to leave the swarm on a node that is participating as a manager. Removing this node leaves 1 managers out of 2. Without a Raft quorum your swarm will be inaccessible.",
];

fn failed(stderr: &str) -> ExecError {
    ExecError::CommandFailed {
        code: Some(1),
        stderr: stderr.to_string(),
    }
}

fn api(status: u16, message: &str) -> ExecError {
    ExecError::DockerApi {
        status,
        message: format!("Docker API GET /v1.52/x returned {status}: {{\"message\":\"{message}\"}}"),
    }
}

#[test]
fn docker_wording_is_classified_in_priority_order() {
    use DockerErrorKind as Kind;

    let cases = [
        ("can't initialize raft node: connection refused", Kind::BehindNat),
        ("dial tcp: i/o timeout", Kind::PeerUnreachable),
        ("rpc error: code = DeadlineExceeded", Kind::QuorumLost),
        (LOST_QUORUM, Kind::QuorumLost),
        (NO_LEADER, Kind::QuorumLost),
        (AT_RISK[0], Kind::QuorumAtRisk),
        (AT_RISK[1], Kind::QuorumAtRisk),
        (AT_RISK[2], Kind::QuorumAtRisk),
        (
            "This node is already part of a swarm. Use \"docker swarm leave\" to leave this swarm and join another one.",
            Kind::AlreadyInSwarm,
        ),
        ("can't find manager in raft memberlist", Kind::LostNode),
        ("node m2 is not down and can't be removed", Kind::NodeNotDown),
        (
            "Swarm is encrypted and needs to be unlocked before it can be used. Please use \"docker swarm unlock\" to unlock it.",
            Kind::SwarmLocked,
        ),
        (
            "Swarm certificates have expired. To replace them, leave the swarm and join again.",
            Kind::CertificatesExpired,
        ),
        ("no such service: web", Kind::Other),
    ];
    for (stderr, kind) in cases {
        assert_eq!(DockerErrorKind::classify(stderr), kind, "{stderr}");
    }
}

#[test]
fn only_a_cluster_without_a_leader_has_lost_quorum() {
    assert!(is_quorum_loss(LOST_QUORUM) && is_quorum_loss(NO_LEADER));
    for risk in AT_RISK {
        assert!(!is_quorum_loss(risk), "{risk}");
        assert!(!manager_unreachable(&failed(risk)), "{risk}");
    }
    assert!(!is_quorum_loss("Cannot connect to the Docker daemon"));
}

#[test]
fn a_manager_that_cannot_answer_is_unreachable() {
    let not_a_manager = "This node is not a swarm manager. Worker nodes can't be used to view or modify cluster state.";
    for error in [
        failed(NO_LEADER),
        failed(LOST_QUORUM),
        api(503, not_a_manager),
        ExecError::Ssh("reset".into()),
    ] {
        assert!(manager_unreachable(&error), "{error}");
    }
    assert!(!manager_unreachable(&failed("no such service: web")));
    assert!(!manager_unreachable(&api(404, "service web not found")));
}

#[test]
fn a_missing_object_is_told_apart_in_both_wordings() {
    let service = DockerObject::Service;
    assert!(is_missing(
        &failed("Status: Error: no such service: web"),
        service,
        "web"
    ));
    assert!(is_missing(&api(404, "service web not found"), service, "web"));
    assert!(message_is_missing(
        "docker error: Docker API GET /v1.52/services/web returned 404 Not Found: service web not found",
        service,
        "Web"
    ));
    assert!(is_missing(&failed("Error: No such node: m2"), DockerObject::Node, "m2"));
    assert!(is_missing(
        &failed("Error response from daemon: network overlay not found"),
        DockerObject::Network,
        "overlay"
    ));

    assert!(!is_missing(&api(500, "service web not found"), service, "web"));
    assert!(!is_missing(&api(404, "network web-net not found"), service, "web"));
    assert!(!is_missing(&failed("service api not found"), service, "web"));
    assert!(!is_missing(&ExecError::Timeout { seconds: 1 }, service, "web"));
}

#[test]
fn a_duplicate_create_is_recognised() {
    for error in [
        failed("Error response from daemon: network with name openoxide already exists"),
        failed("Error response from daemon: rpc error: code = AlreadyExists desc = secret x already exists"),
        api(
            409,
            "rpc error: code = Unknown desc = name conflicts with an existing object",
        ),
    ] {
        assert!(is_already_exists(&error), "{error}");
    }
    assert!(!is_already_exists(&failed("no such network")));
}
