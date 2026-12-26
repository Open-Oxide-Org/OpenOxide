use oxos::docker::handles::TasksHandle;
use oxos::docker::{NodeInspect, TaskInspect};

#[test]
fn task_inspect_names_every_task() {
    let ids = ["a1".to_string(), "b2".to_string()];
    assert_eq!(
        TasksHandle::inspect_args(&ids),
        ["inspect", "--type", "task", "a1", "b2"]
    );
}

#[test]
fn task_and_node_resources_decode_and_default_to_zero() {
    let tasks: Vec<TaskInspect> = serde_json::from_str(
        r#"[{"ID":"t1","NodeID":"n1","Spec":{"Resources":{"Reservations":{"NanoCPUs":500000000,"MemoryBytes":1024}}},
             "Status":{"State":"running"}},
            {"ID":"t2","Spec":{"Resources":null},"Status":{}}]"#,
    )
    .unwrap();
    assert_eq!(tasks[0].node_id, "n1");
    assert_eq!(tasks[0].spec.resources.reservations.nano_cpus, 500_000_000);
    assert_eq!(tasks[0].spec.resources.reservations.memory_bytes, 1024);
    assert_eq!(tasks[1].spec.resources.reservations.nano_cpus, 0);

    let node: NodeInspect =
        serde_json::from_str(r#"{"ID":"n1","Description":{"Resources":{"NanoCPUs":4000000000,"MemoryBytes":2048}}}"#)
            .unwrap();
    assert_eq!(node.description.resources.nano_cpus, 4_000_000_000);
    assert_eq!(node.description.resources.memory_bytes, 2048);
}
