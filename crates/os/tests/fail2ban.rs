//! The `fail2ban-client` builders and parsers, against output captured from 0.11.1 (Ubuntu 20.04),
//! 1.0.2 (Debian 12) and 1.1.0 (Debian 13).

use std::net::IpAddr;

use oxos::OsCli;
use oxos::exec::script::IntoCommand;
use oxos::exec::{CommandExecutor, LocalExecutor};
use oxos::fail2ban::{
    JailName, JailProperty, LogSource, jail_override, parse_actions, parse_affected, parse_banned_times,
    parse_ignore_list, parse_jail_list, parse_jail_snapshots, parse_jail_status, parse_version,
};

macro_rules! fixture {
    ($version:literal, $name:literal) => {
        include_str!(concat!("fixtures/fail2ban/", $version, "/", $name, ".txt"))
    };
}

fn name(text: &str) -> JailName {
    JailName::parse(text).unwrap()
}

#[test]
fn every_release_reports_its_version_and_jails() {
    for (version, list, expected) in [
        (fixture!("0.11", "version"), fixture!("0.11", "status"), "0.11.1"),
        (fixture!("1.0", "version"), fixture!("1.0", "status"), "1.0.2"),
        (fixture!("1.1", "version"), fixture!("1.1", "status"), "1.1.0"),
    ] {
        assert_eq!(parse_version(version).as_deref(), Some(expected));
        assert_eq!(parse_jail_list(list), Some(vec![name("my-web"), name("sshd")]));
    }
    assert_eq!(
        parse_jail_list("Status\n|- Number of jail:\t0\n`- Jail list:\t\n"),
        Some(Vec::new())
    );
    assert_eq!(parse_jail_list("garbage"), None);
}

#[test]
fn a_jail_status_keeps_counts_and_both_address_families() {
    for output in [
        fixture!("0.11", "status_sshd"),
        fixture!("1.0", "status_sshd"),
        fixture!("1.1", "status_sshd"),
    ] {
        let status = parse_jail_status(output).unwrap();
        assert_eq!((status.currently_banned, status.total_banned), (2, 2));
        assert_eq!((status.currently_failed, status.total_failed), (0, 0));
        assert_eq!(status.banned, ["203.0.113.7", "2001:db8::7"]);
    }
    for output in [
        fixture!("0.11", "status_sshd_empty"),
        fixture!("1.0", "status_sshd_empty"),
        fixture!("1.1", "status_sshd_empty"),
    ] {
        assert!(parse_jail_status(output).unwrap().banned.is_empty());
    }
}

#[test]
fn the_log_source_is_a_file_list_or_a_journal_match() {
    let files = parse_jail_status(fixture!("1.0", "status_sshd")).unwrap().source;
    assert_eq!(files, LogSource::Files("/var/log/auth.log".into()));
    let journal = parse_jail_status(fixture!("1.1", "status_sshd")).unwrap().source;
    assert!(matches!(journal, LogSource::Journal(matches) if matches.starts_with("_SYSTEMD_UNIT=ssh.service")));
}

#[test]
fn ban_times_mark_permanent_bans_and_tolerate_the_0_11_error() {
    for output in [fixture!("1.0", "banned_times"), fixture!("1.1", "banned_times")] {
        let times = parse_banned_times(output);
        assert_eq!(times.len(), 3, "{times:?}");
        assert!(times[0].until.as_deref().unwrap().starts_with("2026-12-26 "));
        assert_eq!((times[2].ip.as_str(), &times[2].until), ("198.51.100.0/24", &None));
    }
    assert_eq!(parse_banned_times(fixture!("0.11", "banned_times")).len(), 2);
    assert!(parse_banned_times("year 4461763 is out of range\n").is_empty());
}

#[test]
fn ignore_lists_and_actions_are_read_without_their_headings() {
    assert!(parse_ignore_list(fixture!("1.1", "ignoreip_none")).is_empty());
    assert_eq!(parse_ignore_list(fixture!("1.1", "ignoreip_list")), ["192.0.2.9"]);
    assert_eq!(
        parse_ignore_list("These IP addresses/networks are ignored:\n|- 127.0.0.0/8\n`- ::1\n"),
        ["127.0.0.0/8", "::1"]
    );
    assert_eq!(parse_actions(fixture!("0.11", "actions")), ["dummy"]);
    assert_eq!(parse_affected("1\n"), Some(1));
    assert_eq!(parse_affected("0\n"), Some(0));
}

#[test]
fn a_snapshot_splits_one_script_into_jails() {
    let output = [
        fixture!("1.0", "status_my-web"),
        fixture!("1.0", "ignoreip_none"),
        "198.51.100.0/24 \t2026-12-26 21:18:02 + -1 = 9999-12-31 23:59:59\n",
        fixture!("1.0", "status_sshd"),
        fixture!("1.0", "ignoreip_list"),
        fixture!("1.0", "banned_times"),
    ]
    .concat();

    let jails = parse_jail_snapshots(&output);

    assert_eq!(jails.len(), 2);
    assert_eq!(jails[0].name, name("my-web"));
    assert_eq!(jails[0].status.banned, ["198.51.100.0/24"]);
    assert!(jails[0].ignored.is_empty());
    assert_eq!(jails[0].expiries.len(), 1);
    assert_eq!(jails[1].ignored, ["192.0.2.9"]);
}

#[test]
fn jail_names_cannot_carry_shell_or_ini_syntax() {
    for good in ["sshd", "my-web", "nginx_http.auth", "A1"] {
        assert!(JailName::parse(good).is_some(), "{good}");
    }
    let long = "a".repeat(65);
    for bad in [
        "",
        "-t",
        "--all",
        ".x",
        "a b",
        "a;id",
        "$(id)",
        "x]\n[DEFAULT",
        "DEFAULT",
        "é",
        &long,
    ] {
        assert!(JailName::parse(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn builders_write_the_documented_commands() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let fail2ban = OsCli::new(&executor).fail2ban();
    let jail = fail2ban.jail(name("sshd"));
    let ip: IpAddr = "2001:db8::7".parse().unwrap();

    assert_eq!(
        jail.ban(ip).build_str(),
        "fail2ban-client 'set' 'sshd' 'banip' '2001:db8::7'"
    );
    assert_eq!(
        jail.unban("198.51.100.0/24".parse().unwrap()).build_str(),
        "fail2ban-client 'set' 'sshd' 'unbanip' '198.51.100.0/24'"
    );
    assert_eq!(
        jail.unban("203.0.113.7/32".parse().unwrap()).build_str(),
        "fail2ban-client 'set' 'sshd' 'unbanip' '203.0.113.7'"
    );
    assert!(jail.get(JailProperty::IgnoreIp).build_str().ends_with("'ignoreip'"));
    let script = fail2ban.snapshot_of(&[name("sshd")]).compile();
    assert!(script.contains("'status' 'sshd'"), "{script}");
    assert!(script.contains("'--with-time' || true"), "{script}");
}

#[test]
fn the_override_file_lists_each_jail_and_refuses_what_it_cannot_write() {
    let file = jail_override(&[(name("sshd"), vec!["127.0.0.0/8".into(), "203.0.113.50".into()])]).unwrap();

    assert!(
        file.ends_with("\n[sshd]\nignoreip = 127.0.0.0/8 203.0.113.50\n"),
        "{file}"
    );
    for bad in ["a b", "x\n[DEFAULT]", "%(known/ignoreip)s", ""] {
        assert!(jail_override(&[(name("sshd"), vec![bad.into()])]).is_none(), "{bad:?}");
    }
}
