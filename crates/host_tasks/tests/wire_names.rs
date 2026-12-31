//! The bytes a panel and a host of different releases exchange. The fixtures were recorded before
//! the tasks moved to `#[handler]`; a line changes only if the protocol does.

use std::collections::BTreeSet;
use std::fmt::Debug;

use host_tasks::{HostTask, TaskEvent};
use serde::Serialize;
use serde::de::DeserializeOwned;

const TASKS: &str = include_str!("fixtures/tasks.jsonl");
const EVENTS: &str = include_str!("fixtures/events.jsonl");

fn round_trips<T: Serialize + DeserializeOwned + Debug>(fixtures: &str) {
    for line in fixtures.lines() {
        let value: T = serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}"));
        assert_eq!(serde_json::to_string(&value).unwrap(), line);
    }
}

#[test]
fn every_task_keeps_its_json() {
    round_trips::<HostTask>(TASKS);
}

#[test]
fn every_event_keeps_its_json() {
    round_trips::<TaskEvent>(EVENTS);
}

/// `serde` lists what it knows when it meets a name it does not.
#[test]
fn the_task_names_are_the_recorded_ones() {
    let error = serde_json::from_str::<HostTask>(r#"{"task":"?"}"#)
        .unwrap_err()
        .to_string();
    let (_, known) = error.split_once("expected one of ").expect("a list of names");
    let known: BTreeSet<&str> = known.split('`').skip(1).step_by(2).collect();

    let recorded: BTreeSet<String> = TASKS
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|task| task["task"].as_str().unwrap().to_string())
        .collect();

    assert_eq!(known, recorded.iter().map(String::as_str).collect());
}

#[test]
fn every_recorded_task_is_taken_off_the_wire() {
    for line in TASKS.lines() {
        assert!(HostTask::from_wire(line.as_bytes()).is_some(), "{line}");
    }
}

#[test]
fn a_task_asking_for_something_unknown_is_not_taken() {
    let known = r#"{"task":"guarded_unban","jail":"sshd","target":"10.0.0.0/8"}"#;
    assert!(HostTask::from_wire(known.as_bytes()).is_some());

    for newer in [
        r#"{"task":"guarded_unban","jail":"sshd","target":"10.0.0.0/8","dry_run":true}"#,
        r#"{"task":"service_lifecycle","target":{"kind":"scale","stack":"s","replicas":0,"drain":false}}"#,
    ] {
        assert!(HostTask::from_wire(newer.as_bytes()).is_none(), "{newer}");
    }

    let unset = r#"{"task":"guarded_unban","jail":"sshd","target":"10.0.0.0/8","dry_run":null}"#;
    assert!(HostTask::from_wire(unset.as_bytes()).is_some());
}
