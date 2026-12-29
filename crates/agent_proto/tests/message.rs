use agent_proto::message::{Capability, ControlReply, ControlRequest, HostHello, Open, StreamKind};
use serde_json::json;

#[test]
fn messages_have_a_stable_json_shape() {
    let open = Open {
        protocol: 1,
        stream: StreamKind::Control,
        accept: Default::default(),
    };
    assert_eq!(
        serde_json::to_value(open).unwrap(),
        json!({"protocol": 1, "stream": "control", "accept": "identity"})
    );
    assert_eq!(
        serde_json::to_value(ControlRequest::Ping { seq: 4 }).unwrap(),
        json!({"type": "ping", "seq": 4})
    );
}

#[test]
fn a_newer_host_can_add_fields_and_capabilities() {
    let reply: ControlReply = serde_json::from_value(json!({
        "type": "hello",
        "protocol": 1,
        "agent_version": "9.0.0",
        "instance_id": "abc",
        "arch": "aarch64",
        "capabilities": ["exec", "teleport"],
        "added_later": true,
    }))
    .unwrap();

    assert_eq!(
        reply,
        ControlReply::Hello(HostHello {
            protocol: 1,
            agent_version: "9.0.0".into(),
            instance_id: "abc".into(),
            arch: "aarch64".into(),
            capabilities: vec![Capability::Exec, Capability::Unknown],
        })
    );
}
