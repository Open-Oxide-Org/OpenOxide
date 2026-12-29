use std::fs;
use std::process::Command;

use oxos::process::table::*;

/// A `/proc` with one host process, one container process and a kernel thread.
struct Fixture {
    root: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self {
            root: tempfile::tempdir().unwrap(),
        };
        fixture.write("passwd", "root:x:0:0::/root:/bin/sh\nweb:x:33:33::/:/bin/false\n");
        fixture.write("meminfo", "MemTotal: 1000 kB\nMemAvailable: 400 kB\n");
        fixture.write("loadavg", "0.50 0.40 0.30 1/100 42\n");
        fixture.write("uptime", "1000.00 900.00\n");
        fixture.cpu(1000, 3000);
        fixture.process(50, "node (main)", 1, 0, 100, 33, "0::/system.slice/app.service");
        fixture.process(60, "redis", 1, 0, 0, 0, "0::/system.slice/docker-abc.scope");
        fixture.process(2, "kthreadd", 0, 0x0020_0000, 0, 0, "0::/");
        fixture
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn cpu(&self, busy: u64, idle: u64) {
        let stat = format!("cpu  {busy} 0 0 {idle} 0 0 0 0 0 0\ncpu0 0 0 0 0\ncpu1 0 0 0 0\n");
        self.write("stat", &stat);
    }

    #[allow(clippy::too_many_arguments)]
    fn process(&self, pid: u32, name: &str, ppid: u32, flags: u64, ticks: u64, uid: u32, cgroup: &str) {
        let stat = format!("{pid} ({name}) S {ppid} 1 1 0 -1 {flags} 0 0 0 0 {ticks} 0 0 0 20 0 4 0 5000 0 0\n");
        self.write(&format!("{pid}/stat"), &stat);
        self.write(
            &format!("{pid}/status"),
            &format!("Uid:\t{uid}\t{uid}\nVmRSS:\t64 kB\n"),
        );
        self.write(&format!("{pid}/cmdline"), "node\0server.js\0");
        self.write(&format!("{pid}/cgroup"), cgroup);
    }

    fn reader(&self) -> ProcFs {
        ProcFs {
            proc: self.root.path().to_path_buf(),
            passwd: self.root.path().join("passwd"),
        }
    }
}

#[test]
fn reads_processes_and_measures_cpu_between_two_readings() {
    let fixture = Fixture::new();
    let earlier = fixture.reader().sample().unwrap();
    // 200 jiffies over two cores, 100 of them busy, 50 of them by pid 50.
    fixture.cpu(1100, 3100);
    fixture.process(50, "node (main)", 1, 0, 150, 33, "0::/system.slice/app.service");
    let table = fixture.reader().sample().unwrap().table(&earlier);

    assert_eq!((table.cores, table.total), (2, 3));
    assert_eq!(table.cpu_percent, 50.0);
    assert_eq!((table.mem_used, table.mem_total), (600 * 1024, 1000 * 1024));
    assert_eq!((table.load1, table.load5, table.load15), (0.5, 0.4, 0.3));

    let entry = |pid| table.processes.iter().find(|process| process.pid == pid).unwrap();
    let node = entry(50);
    assert_eq!(node.name, "node (main)");
    assert_eq!(node.command, "node server.js");
    assert_eq!(node.user, "web");
    assert_eq!(node.cpu_percent, 50.0);
    assert_eq!((node.rss_bytes, node.threads, node.start_id), (64 * 1024, 4, 5000));
    assert_eq!((node.scope, node.protection), (ProcessScope::Host, None));
    assert_eq!(entry(60).scope, ProcessScope::Docker);
    assert_eq!(entry(2).protection, Some(Protection::Kernel));
}

#[test]
fn a_reused_pid_starts_from_no_cpu() {
    let fixture = Fixture::new();
    let mut earlier = fixture.reader().sample().unwrap();
    for process in &mut earlier.processes {
        process.stat.start_ticks = 1;
        process.stat.ticks = 0;
    }
    fixture.cpu(1100, 3100);
    let table = fixture.reader().sample().unwrap().table(&earlier);
    assert!(table.processes.iter().all(|process| process.cpu_percent == 0.0));
}

#[test]
fn system_services_are_flagged_and_only_init_and_kernel_blocked() {
    let host = |pid, name| Protection::of(pid, name, ProcessScope::Host);
    assert_eq!(host(1, "anything"), Some(Protection::Init));
    assert_eq!(host(10, "openoxide-host"), Some(Protection::Agent));
    assert_eq!(host(10, "dockerd"), Some(Protection::Docker));
    assert_eq!(host(10, "containerd-shim"), Some(Protection::Containerd));
    assert_eq!(host(10, "systemd-journal"), Some(Protection::Systemd));
    assert_eq!(host(10, "sshd-session"), Some(Protection::Ssh));
    assert_eq!(host(10, "postgres"), None);

    assert!(Protection::Init.blocks() && Protection::Kernel.blocks());
    for protection in [
        Protection::Agent,
        Protection::Docker,
        Protection::Containerd,
        Protection::Systemd,
        Protection::Ssh,
    ] {
        assert!(!protection.blocks(), "{protection:?}");
    }
}

#[test]
fn refuses_init_kernel_changed_and_missing_processes() {
    let fixture = Fixture::new();
    fixture.process(70, "dockerd", 1, 0, 0, 0, "0::/");
    let reader = fixture.reader();
    let signal = |pid: u32, name: &str, start_id: u64| {
        let target = SignalTarget {
            pid,
            name: name.into(),
            start_id,
        };
        reader.signal(&target, ProcessSignal::Term)
    };
    // Each pid here is one the real host must never receive a signal for, so none may get through.
    assert!(matches!(signal(0, "swapper", 0), Err(SignalError::Protected(0, _))));
    assert!(matches!(signal(1, "systemd", 0), Err(SignalError::Protected(1, _))));
    assert!(matches!(signal(u32::MAX, "x", 0), Err(SignalError::Gone(_))));
    assert!(matches!(
        signal(2, "kthreadd", 5000),
        Err(SignalError::Protected(2, Protection::Kernel))
    ));
    assert!(matches!(signal(70, "dockerd", 1), Err(SignalError::Changed(70))));
    assert!(matches!(signal(50, "other", 5000), Err(SignalError::Changed(50))));
    assert!(matches!(signal(50, "node (main)", 1), Err(SignalError::Changed(50))));
    assert!(matches!(signal(999, "gone", 0), Err(SignalError::Gone(999))));
}

#[test]
fn critical_processes_may_be_signalled_once_verified() {
    let fixture = Fixture::new();
    for (pid, name) in [
        (70, "dockerd"),
        (71, "sshd"),
        (72, "systemd-journal"),
        (73, "openoxide-host"),
    ] {
        fixture.process(pid, name, 1, 0, 0, 0, "0::/");
        // `verify` sends nothing, so no real process is at risk.
        let target = SignalTarget {
            pid,
            name: name.into(),
            start_id: 5000,
        };
        fixture.reader().verify(&target).unwrap();
    }
}

#[test]
fn signals_the_listed_process() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let reader = ProcFs::default();
    // Until `exec` the child still carries the test's name.
    let listed = loop {
        let sample = reader.sample().unwrap();
        if let Some(found) = sample
            .processes
            .iter()
            .find(|process| process.pid == child.id() && process.stat.name == "sleep")
        {
            break found.stat.clone();
        }
    };
    let target = SignalTarget {
        pid: child.id(),
        name: listed.name,
        start_id: listed.start_ticks,
    };
    reader.signal(&target, ProcessSignal::Kill).unwrap();
    assert!(!child.wait().unwrap().success());
}

fn entry(pid: u32, cpu_percent: f64, rss_bytes: u64) -> ProcessEntry {
    ProcessEntry {
        pid,
        ppid: 1,
        name: "p".into(),
        command: "p".into(),
        user: "root".into(),
        state: ProcessState::Sleeping,
        cpu_percent,
        rss_bytes,
        threads: 1,
        uptime_seconds: 1,
        start_id: 0,
        scope: ProcessScope::Host,
        protection: None,
    }
}

#[test]
fn the_cap_keeps_both_the_busiest_and_the_largest() {
    let mut processes: Vec<_> = (2..3000).map(|pid| entry(pid, 0.0, 1)).collect();
    processes[1500].cpu_percent = 90.0;
    processes[1700].rss_bytes = 1 << 30;
    cap_processes(&mut processes, PROCESS_LIMIT);

    assert_eq!(processes.len(), PROCESS_LIMIT);
    assert!(processes.iter().any(|process| process.cpu_percent == 90.0));
    assert!(processes.iter().any(|process| process.rss_bytes == 1 << 30));
}

#[test]
fn a_long_command_line_is_cut() {
    let fixture = Fixture::new();
    fixture.write("50/cmdline", &"x".repeat(10_000));
    let sample = fixture.reader().sample().unwrap();
    let node = sample.processes.iter().find(|process| process.pid == 50).unwrap();
    assert_eq!(node.command.len(), COMMAND_LIMIT);
}
