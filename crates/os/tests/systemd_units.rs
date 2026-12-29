use oxos::OsCli;
use oxos::exec::{CommandExecutor, IntoCommand, LocalExecutor};
use oxos::service::{
    ActiveState, EnableState, TimerTime, UnitKind, UnitName, UnitProperty, parse_timers, parse_unit_details,
    parse_unit_names,
};

#[test]
fn unit_names_cannot_be_options_globs_paths_or_templates() {
    for name in [
        "nginx.service",
        "getty@tty1.service",
        "a\\x2db.timer",
        "ssh@.service.d@1.service",
    ] {
        assert!(UnitName::parse(name).is_some(), "{name}");
    }
    for name in [
        "",
        ".service",
        "-H.service",
        "*.service",
        "a b.service",
        "/etc/x.service",
        "getty@.service",
        "multi-user.target",
        "nginx",
    ] {
        assert!(UnitName::parse(name).is_none(), "{name}");
    }
}

#[test]
fn show_blocks_are_read_one_unit_each() {
    let output = "Id=sshd.service\nNames=sshd.service ssh.service\nDescription=OpenSSH = server\nLoadState=loaded\n\
                  ActiveState=active\nSubState=running\nUnitFileState=enabled\nMemoryCurrent=5783552\nNRestarts=2\n\
                  ActiveEnterTimestampMonotonic=9148631\n\nId=gone.service\nLoadState=not-found\n\
                  ActiveState=inactive\nUnitFileState=\nMemoryCurrent=[not set]\nActiveEnterTimestampMonotonic=0\n";
    let units = parse_unit_details(output);

    assert_eq!(units.len(), 2);
    let sshd = &units[0];
    assert_eq!(sshd.names, ["sshd.service", "ssh.service"]);
    assert_eq!(sshd.description, "OpenSSH = server");
    assert_eq!(sshd.active_state, ActiveState::Active);
    assert_eq!(sshd.enable_state, EnableState::Enabled);
    assert_eq!(sshd.memory_bytes, Some(5_783_552));
    assert_eq!(sshd.restarts, Some(2));
    let gone = &units[1];
    assert!(!gone.loaded);
    assert_eq!((gone.memory_bytes, gone.active_since_usec), (None, None));
}

#[test]
fn lists_leave_out_templates_aliases_and_other_kinds() {
    let output = "nginx.service enabled enabled\nssh.service alias -\ngetty@.service enabled enabled\n\
                  ● bad.service loaded failed failed Broken\nfstrim.timer enabled enabled\n";
    let names: Vec<String> = parse_unit_names(output, UnitKind::Service)
        .iter()
        .map(|name| name.as_str().to_string())
        .collect();

    assert_eq!(names, ["nginx.service", "bad.service"]);
}

#[test]
fn timers_are_read_from_json_and_from_the_table() {
    let json = r#"[{"next":1798535707606911,"left":1,"last":0,"passed":0,"unit":"a.timer","activates":"a.service"}]"#;
    let timers = parse_timers(json);
    assert_eq!(timers[0].next, Some(TimerTime::Epoch(1_798_535_707_606_911)));
    assert_eq!(timers[0].last, None);

    let table = "Tue 2026-12-29 14:45:07 IST 2h 5min Tue 2026-12-29 11:32:02 IST 1h ago a.timer a.service\n\
                 -                              - Wed 2026-12-30 00:00:00 IST     11h b.timer b.service\n";
    let timers = parse_timers(table);
    assert_eq!(
        timers[0].next,
        Some(TimerTime::Printed("2026-12-29 14:45:07 IST".into()))
    );
    assert_eq!(
        timers[0].last,
        Some(TimerTime::Printed("2026-12-29 11:32:02 IST".into()))
    );
    assert_eq!(timers[0].activates.as_deref(), Some("a.service"));
    assert_eq!(timers[1].next, None);
    assert_eq!(
        timers[1].last,
        Some(TimerTime::Printed("2026-12-30 00:00:00 IST".into()))
    );
}

#[test]
fn builders_quote_every_argument() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let os = OsCli::new(&executor);
    let name = UnitName::parse("a-b.service").unwrap();

    assert_eq!(
        os.service_api().show_units(&[name], &[UnitProperty::Id]).build_str(),
        "systemctl 'show' '--property=Id' 'a-b.service'"
    );
    assert_eq!(
        os.service_api().list_unit_files(UnitKind::Timer).build_str(),
        "systemctl 'list-unit-files' '--type=timer' '--plain' '--no-legend' '--no-pager'"
    );
    assert_eq!(
        os.service("nginx.service").cat().build_str(),
        "systemctl 'cat' '--no-pager' 'nginx.service'"
    );
}

#[test]
fn the_quick_listing_gives_names_states_and_descriptions() {
    let listing = "ssh.service loaded active running OpenBSD Secure Shell server\n\
                   ● nginx.service loaded failed failed A high performance web server\n\
                   gone.service not-found inactive dead gone.service\n\
                   dbus.socket loaded active running D-Bus Socket\n";
    let units = oxos::service::parse_listed_units(listing, UnitKind::Service);

    let ids: Vec<&str> = units.iter().map(|unit| unit.id.as_str()).collect();
    assert_eq!(ids, ["ssh.service", "nginx.service"]);
    assert_eq!(units[0].description, "OpenBSD Secure Shell server");
    assert_eq!(units[0].sub_state, "running");
    assert_eq!(units[1].active_state, ActiveState::Failed);
    assert_eq!(units[1].enable_state, EnableState::Unknown);
}
