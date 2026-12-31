use oxos::exec::{CommandExecutor, LocalExecutor};
use oxos::journal::*;

fn executor() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

#[test]
fn a_bare_read_is_bounded_json() {
    let executor = executor();

    assert_eq!(
        JournalBuilder::new(&executor).argv(),
        [
            "--quiet",
            "--no-pager",
            "--output=json",
            "--output-fields=MESSAGE,PRIORITY,SYSLOG_IDENTIFIER,_COMM,_PID,_SYSTEMD_UNIT",
            "--lines=200",
        ]
    );
}

#[test]
fn filters_become_options_and_matches() {
    let executor = executor();

    let argv = JournalBuilder::new(&executor)
        .unit(JournalUnit::parse("getty@tty1.service").unwrap())
        .priority(JournalPriority::Warning)
        .since(JournalSince::Minutes(15))
        .grep("a.b (x)")
        .lines(50_000)
        .kernel()
        .auth()
        .argv();

    assert_eq!(
        argv[4..],
        [
            "--lines=1000",
            "--unit=getty@tty1.service",
            "--priority=warning",
            "--since=-15min",
            r"--grep=a\.b\ \(x\)",
            "--case-sensitive=false",
            "_TRANSPORT=kernel",
            "SYSLOG_FACILITY=4",
            "SYSLOG_FACILITY=10",
        ]
    );
}

#[test]
fn a_cursor_replaces_the_time_range() {
    let executor = executor();

    let argv = JournalBuilder::new(&executor)
        .since(JournalSince::Days(1))
        .after_cursor(JournalCursor::parse("s=ab;i=1;b=cd;m=2;t=3;x=4").unwrap())
        .argv();

    assert!(argv.contains(&"--after-cursor=s=ab;i=1;b=cd;m=2;t=3;x=4".to_string()));
    assert!(!argv.iter().any(|arg| arg.starts_with("--since")));
}

#[test]
fn options_and_globs_are_not_unit_names_or_cursors() {
    for name in ["", "--all", "*.service", "a b", "a;b", "$(id)"] {
        assert_eq!(JournalUnit::parse(name), None, "{name}");
    }
    assert_eq!(JournalCursor::parse("x y"), None);
    assert_eq!(JournalCursor::parse(""), None);
}

#[test]
fn messages_are_read_as_text_bytes_repeats_or_withheld() {
    let line = |at: u32, message: &str| format!(r#"{{"__CURSOR":"c{at}","__REALTIME_TIMESTAMP":"{at}",{message}}}"#);
    let output = [
        line(
            1,
            r#""MESSAGE":"plain","PRIORITY":"3","_COMM":"sshd","_PID":"42","_SYSTEMD_UNIT":"ssh.service""#,
        ),
        line(2, r#""MESSAGE":[104,105,255]"#),
        line(3, r#""MESSAGE":["one",[116,119,111]]"#),
        line(4, r#""MESSAGE":null"#),
        "-- No entries --".to_string(),
    ]
    .join("\n");

    let entries = parse_journal(&output);

    let messages: Vec<&str> = entries.iter().map(|entry| entry.message.as_str()).collect();
    assert_eq!(
        messages,
        ["plain", "hi\u{fffd}", "one\ntwo", "[message too large to show]"]
    );
    let first = &entries[0];
    assert_eq!(
        (first.cursor.as_str(), first.time_us, first.priority),
        ("c1", 1, Some(3))
    );
    assert_eq!((first.identifier.as_deref(), first.pid), (Some("sshd"), Some(42)));
    assert_eq!(first.unit.as_deref(), Some("ssh.service"));
}

#[test]
fn newest_first_output_is_put_back_in_order_and_long_messages_are_cut() {
    let long = "é".repeat(4000);
    let output = format!(
        "{}\n{}",
        r#"{"__CURSOR":"b","__REALTIME_TIMESTAMP":"2","MESSAGE":"late"}"#,
        format_args!(r#"{{"__CURSOR":"a","__REALTIME_TIMESTAMP":"1","MESSAGE":"{long}"}}"#),
    );

    let entries = parse_journal(&output);

    assert_eq!(entries[0].cursor, "a");
    assert_eq!(entries[1].cursor, "b");
    assert!(entries[0].message.len() <= 4096 + '…'.len_utf8());
    assert!(entries[0].message.ends_with('…'));
}

#[test]
fn units_are_sorted_services_without_session_scopes() {
    let units = parse_units("ssh.service\nsession-1.scope\ncron.service\nssh.service\n");

    let names: Vec<&str> = units.iter().map(JournalUnit::as_str).collect();
    assert_eq!(names, ["cron.service", "ssh.service"]);
}

#[tokio::test]
async fn a_search_that_matches_nothing_is_an_empty_read() {
    if std::process::Command::new("journalctl")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let executor = executor();

    let entries = JournalBuilder::new(&executor)
        .since(JournalSince::Minutes(1))
        .grep("openoxide-no-such-line-7f3a")
        .run()
        .await
        .unwrap();

    assert_eq!(entries, []);
}

fn page(messages: &[&str]) -> JournalPage {
    let entry = |(at, message): (usize, &&str)| JournalEntry {
        cursor: format!("c={at}"),
        time_us: at as u64,
        priority: None,
        identifier: None,
        unit: None,
        pid: None,
        message: message.to_string(),
    };
    JournalPage {
        entries: messages.iter().enumerate().map(entry).collect(),
        volatile: false,
        paged_back: false,
    }
}

#[test]
fn a_page_too_big_to_send_drops_the_far_end() {
    let long = "x".repeat(1000);
    let messages = [long.as_str(); 4];

    let mut fresh = page(&messages);
    fresh.fit(2500, false);
    let mut followed = page(&messages);
    followed.fit(2500, true);

    let times = |page: &JournalPage| page.entries.iter().map(|entry| entry.time_us).collect::<Vec<_>>();
    assert_eq!(times(&fresh), [2, 3]);
    assert_eq!(times(&followed), [0, 1]);
}

#[test]
fn a_query_from_the_wire_is_checked_before_it_becomes_a_command() {
    let executor = executor();
    let refused = |query: JournalQuery| query.builder(&executor).err();

    assert_eq!(
        refused(JournalQuery {
            source: JournalSource::Unit("--all".into()),
            ..Default::default()
        }),
        Some(InvalidJournalQuery::Unit)
    );
    assert_eq!(
        refused(JournalQuery {
            after: Some("a b".into()),
            ..Default::default()
        }),
        Some(InvalidJournalQuery::Cursor)
    );
}

#[test]
fn reading_backwards_starts_before_the_oldest_entry_shown() {
    let executor = executor();

    let argv = JournalQuery {
        before: Some("s=1;i=2".into()),
        since: Some(JournalSince::Hours(1)),
        lines: Some(100),
        ..Default::default()
    }
    .builder(&executor)
    .unwrap()
    .argv();

    assert!(argv.contains(&"--reverse".to_owned()));
    assert!(argv.contains(&"--after-cursor=s=1;i=2".to_owned()));
    assert!(!argv.iter().any(|option| option.starts_with("--since")));
}

#[test]
fn a_host_that_predates_paging_back_is_recognised() {
    let old: JournalPage = serde_json::from_str(r#"{"entries":[],"volatile":false}"#).unwrap();

    assert!(!old.paged_back);
}

#[test]
fn a_follow_keeps_the_filters_and_leaves_the_paging_to_reads() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let argv = JournalQuery {
        source: JournalSource::Unit("nginx.service".into()),
        priority: Some(JournalPriority::Error),
        after: Some("s=1;i=2".into()),
        since: Some(JournalSince::Hours(1)),
        lines: Some(500),
        ..Default::default()
    }
    .builder(&executor)
    .unwrap()
    .follow_argv();

    assert_eq!(argv[0], "--follow");
    assert!(argv.contains(&"--lines=1".to_owned()));
    assert!(argv.contains(&"--unit=nginx.service".to_owned()));
    assert!(argv.contains(&"--priority=err".to_owned()));
    for paging in ["--since", "--after-cursor", "--reverse"] {
        assert!(!argv.iter().any(|option| option.starts_with(paging)), "{argv:?}");
    }
}
