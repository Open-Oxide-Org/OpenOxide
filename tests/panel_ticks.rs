use app::runs_panel_ticks;
use laravel::foundation::Host;

fn worker() -> Host {
    Host::Worker {
        connection: "database".to_owned(),
        queues: vec!["deploys".to_owned()],
    }
}

#[test]
fn serve_all_runs_panel_ticks_whichever_member_started_them() {
    for host in [Host::Server, worker(), Host::Command("schedule:run".to_owned())] {
        assert!(runs_panel_ticks(&host, Some("serve:all")), "{host:?}");
    }
}

#[test]
fn the_server_runs_panel_ticks() {
    assert!(runs_panel_ticks(&Host::Server, Some("serve")));
    assert!(runs_panel_ticks(&Host::Server, None));
}

#[test]
fn a_standalone_worker_or_command_leaves_panel_ticks_to_the_server() {
    assert!(!runs_panel_ticks(&worker(), Some("queue:work")));
    assert!(!runs_panel_ticks(
        &Host::Command("feeds:watch".to_owned()),
        Some("feeds:watch")
    ));
}
