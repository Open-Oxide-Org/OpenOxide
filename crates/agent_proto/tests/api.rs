use agent_proto::api::StreamKind;
use agent_proto::message::Open;

/// Every name a released host or panel may send. A new variant fails to compile in `name`.
const WIRE: [(StreamKind, &str); 37] = [
    (StreamKind::Control, "control"),
    (StreamKind::GetServerMetrics, "get_server_metrics"),
    (StreamKind::StreamServerMetrics, "stream_server_metrics"),
    (StreamKind::GetMetricsHistory, "get_metrics_history"),
    (StreamKind::StreamContainerStats, "stream_container_stats"),
    (StreamKind::GetContainerStates, "get_container_states"),
    (StreamKind::WatchContainerStates, "watch_container_states"),
    (StreamKind::ExecTask, "exec_task"),
    (StreamKind::RunScript, "run_script"),
    (StreamKind::RunTask, "run_task"),
    (StreamKind::AttachExec, "attach_exec"),
    (StreamKind::CancelExec, "cancel_exec"),
    (StreamKind::Shell, "shell"),
    (StreamKind::UploadFile, "upload_file"),
    (StreamKind::DbStudio, "db_studio"),
    (StreamKind::DbInsights, "db_insights"),
    (StreamKind::ApplyUpdate, "apply_update"),
    (StreamKind::ListProcesses, "list_processes"),
    (StreamKind::SignalProcess, "signal_process"),
    (StreamKind::ReadJournal, "read_journal"),
    (StreamKind::ListJournalUnits, "list_journal_units"),
    (StreamKind::ListUnits, "list_units"),
    (StreamKind::ReadDocker, "read_docker"),
    (StreamKind::ReadFirewall, "read_firewall"),
    (StreamKind::LookupUnit, "lookup_unit"),
    (StreamKind::ReadUnit, "read_unit"),
    (StreamKind::ActOnUnit, "act_on_unit"),
    (StreamKind::ListMounts, "list_mounts"),
    (StreamKind::ScanFolder, "scan_folder"),
    (StreamKind::ListListeningSockets, "list_listening_sockets"),
    (StreamKind::SearchPackages, "search_packages"),
    (StreamKind::ReadHostFiles, "read_host_files"),
    (StreamKind::ApplyHostFiles, "apply_host_files"),
    (StreamKind::ListHostTree, "list_host_tree"),
    (StreamKind::TailUnitLog, "tail_unit_log"),
    (StreamKind::WriteUnitLog, "write_unit_log"),
    (StreamKind::Unknown, "unknown"),
];

fn listed(kind: StreamKind) {
    match kind {
        StreamKind::Control
        | StreamKind::GetServerMetrics
        | StreamKind::StreamServerMetrics
        | StreamKind::GetMetricsHistory
        | StreamKind::StreamContainerStats
        | StreamKind::GetContainerStates
        | StreamKind::WatchContainerStates
        | StreamKind::ExecTask
        | StreamKind::RunScript
        | StreamKind::RunTask
        | StreamKind::AttachExec
        | StreamKind::CancelExec
        | StreamKind::Shell
        | StreamKind::UploadFile
        | StreamKind::DbStudio
        | StreamKind::TailUnitLog
        | StreamKind::DbInsights
        | StreamKind::ApplyUpdate
        | StreamKind::ListProcesses
        | StreamKind::SignalProcess
        | StreamKind::ReadJournal
        | StreamKind::ListJournalUnits
        | StreamKind::ListUnits
        | StreamKind::ReadDocker
        | StreamKind::ReadFirewall
        | StreamKind::LookupUnit
        | StreamKind::ReadUnit
        | StreamKind::ActOnUnit
        | StreamKind::ListMounts
        | StreamKind::ScanFolder
        | StreamKind::ListListeningSockets
        | StreamKind::SearchPackages
        | StreamKind::ReadHostFiles
        | StreamKind::ApplyHostFiles
        | StreamKind::ListHostTree
        | StreamKind::WriteUnitLog
        | StreamKind::Unknown => {}
    }
}

#[test]
fn every_stream_kind_keeps_its_wire_bytes() {
    for (stream, name) in WIRE {
        listed(stream);
        let json = format!(r#"{{"protocol":1,"stream":"{name}","accept":"identity"}}"#);
        assert_eq!(
            serde_json::to_string(&Open {
                protocol: 1,
                stream,
                accept: Default::default(),
            })
            .unwrap(),
            json
        );
        assert_eq!(serde_json::from_str::<Open>(&json).unwrap().stream, stream);
    }
}

#[test]
fn a_newer_panels_call_reads_as_unknown() {
    let open: Open = serde_json::from_str(r#"{"protocol":1,"stream":"teleport"}"#).unwrap();

    assert_eq!(open.stream, StreamKind::Unknown);
}
