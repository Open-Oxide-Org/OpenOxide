//! What the file manager allows on a path, decided without touching a host.

use app::services::server::file_policy::{EntryName, PathWarning, RemotePath};

fn path(text: &str) -> RemotePath {
    RemotePath::parse(text).unwrap()
}

#[test]
fn only_clean_absolute_paths_are_accepted() {
    for refused in ["", "etc", "/etc/../root", "/a/./b", "/a\0b"] {
        assert!(RemotePath::parse(refused).is_err(), "{refused:?}");
    }
    assert_eq!(path("//etc///hosts/").as_str(), "/etc/hosts");
    assert_eq!(path("/").split(), None);
    assert_eq!(path("/etc").split(), Some(("/", "etc")));
}

#[test]
fn sensitive_paths_carry_a_warning_and_neighbours_do_not() {
    let expected = [
        ("/proc/cpuinfo", Some(PathWarning::Kernel)),
        ("/sys", Some(PathWarning::Kernel)),
        ("/dev/sda", Some(PathWarning::Kernel)),
        ("/root/notes", Some(PathWarning::Secrets)),
        ("/home/ada/.ssh/id_ed25519", Some(PathWarning::Secrets)),
        ("/etc/shadow", Some(PathWarning::Secrets)),
        ("/opt/openoxide/compose", Some(PathWarning::PanelData)),
        ("/var/lib/docker/volumes", Some(PathWarning::DockerData)),
        ("/etc/hosts", Some(PathWarning::System)),
        ("/home/ada", None),
        ("/etcetera", None),
        ("/devices", None),
    ];
    for (text, warning) in expected {
        assert_eq!(path(text).warning(), warning, "{text}");
    }
}

#[test]
fn the_root_top_level_and_critical_paths_cannot_be_removed() {
    for kept in [
        "/",
        "/etc",
        "/home",
        "/srv",
        "/var/lib",
        "/etc/passwd",
        "/opt/openoxide",
        "/proc/1",
    ] {
        assert!(path(kept).ensure_removable().is_err(), "{kept}");
    }
    for allowed in [
        "/etc/nginx/conf.d/site.conf",
        "/home/ada",
        "/var/lib/docker/volumes/data",
    ] {
        assert!(path(allowed).ensure_removable().is_ok(), "{allowed}");
    }
}

#[test]
fn kernel_filesystems_are_read_only() {
    assert!(path("/proc/sys/vm/swappiness").ensure_writable().is_err());
    assert!(path("/etc/hosts").ensure_writable().is_ok());
}

#[test]
fn a_new_name_cannot_climb_or_nest() {
    for refused in ["", ".", "..", "a/b", "a\nb", &"x".repeat(256)] {
        assert!(EntryName::parse(refused).is_err(), "{refused:?}");
    }
    assert!(EntryName::parse(" spaced .env ").is_ok());
}

#[test]
fn another_spelling_of_a_critical_path_is_the_same_path() {
    for spelled in ["//usr", "/usr/", "///", "//etc//passwd/", "/var//lib/docker/"] {
        assert!(path(spelled).ensure_removable().is_err(), "{spelled}");
    }
    for climbing in ["/./usr", "/etc/../usr", "/usr/.", "usr", ""] {
        assert!(RemotePath::parse(climbing).is_err(), "{climbing}");
    }
}
