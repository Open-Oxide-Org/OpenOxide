use app::services::swarm::workload::{NodeWorkload, conceal, summarise};
use app::services::swarm::{SwarmNode, SwarmOverview};
use os::docker::{NodeInspect, TaskInspect, TaskSummary};
use serde_json::{Value, json};

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("fixture")
}

fn node(id: &str) -> NodeInspect {
    decode(json!({ "ID": id, "Description": { "Resources": { "NanoCPUs": 4_000_000_000u64, "MemoryBytes": 8192 } } }))
}

fn task(id: &str, node: &str, state: &str, cpu: u64) -> TaskInspect {
    decode(json!({
        "ID": id,
        "NodeID": node,
        "Spec": { "Resources": { "Reservations": { "NanoCPUs": cpu, "MemoryBytes": 100 } } },
        "Status": { "State": state },
    }))
}

fn row(id: &str, name: &str) -> TaskSummary {
    decode(json!({ "ID": id, "Name": name }))
}

#[test]
fn reservations_and_running_tasks_are_summed_per_node() {
    let rows = [
        row("aaa", "web.1"),
        row("bbb", "web.2"),
        row("ccc", "agent.n1"),
        row("ddd", "db.1"),
    ];
    let tasks = [
        task("aaa111", "n1", "running", 5),
        task("bbb111", "n1", "running", 5),
        task("ccc111", "n1", "running", 0),
        // Scheduled but not up: its reservation is already held.
        task("ddd111", "n1", "preparing", 7),
    ];
    let workloads = summarise(&[node("n1"), node("n2")], &rows, &tasks);

    let busy = &workloads["n1"];
    assert_eq!((busy.nano_cpus, busy.memory_bytes), (4_000_000_000, 8192));
    assert_eq!((busy.reserved_nano_cpus, busy.reserved_memory_bytes), (17, 400));
    assert_eq!(busy.running_tasks, 3);
    let services: Vec<_> = busy
        .services
        .iter()
        .map(|s| (s.name.as_deref(), s.running_tasks))
        .collect();
    assert_eq!(services, [(Some("agent"), 1), (Some("web"), 2)]);

    let idle = &workloads["n2"];
    assert_eq!((idle.running_tasks, idle.reserved_nano_cpus), (0, 0));
}

#[test]
fn concealing_drops_hidden_nodes_and_names_across_workspaces() {
    let mut workloads = summarise(
        &[node("n1"), node("n2")],
        &[row("aaa", "web.1")],
        &[task("aaa1", "n1", "running", 1)],
    );
    let shown: Vec<SwarmNode> = vec![decode(json!({
        "id": "n1", "hostname": "h", "role": "manager", "availability": "active", "status": "ready",
        "addr": "", "leader": true, "reachability": null, "engine_version": "", "labels": {}, "current": false,
    }))];

    let mut same_workspace = workloads.clone();
    conceal(&mut same_workspace, &shown, false);
    assert_eq!(same_workspace.keys().collect::<Vec<_>>(), ["n1"]);
    assert_eq!(same_workspace["n1"].services[0].name.as_deref(), Some("web"));

    conceal(&mut workloads, &shown, true);
    assert_eq!(workloads["n1"].services[0].name, None);
    assert_eq!(workloads["n1"].running_tasks, 1);
}

#[test]
fn snapshots_stored_before_workloads_still_load() {
    let mut stored = serde_json::to_value(SwarmOverview::default()).unwrap();
    stored.as_object_mut().unwrap().remove("workloads");
    let overview: SwarmOverview = decode(stored);
    assert_eq!(
        overview.workloads,
        std::collections::BTreeMap::<String, NodeWorkload>::new()
    );
}
