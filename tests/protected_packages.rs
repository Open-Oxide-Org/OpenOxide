use app::services::server::protected_packages::{ProtectedGroup, protection};

#[test]
fn every_group_protects_its_packages() {
    for (name, group) in [
        ("systemd-resolved", ProtectedGroup::System),
        ("libpam-modules", ProtectedGroup::System),
        ("libc6", ProtectedGroup::Libc),
        ("glibc-common", ProtectedGroup::Libc),
        ("coreutils", ProtectedGroup::Libc),
        ("sudo", ProtectedGroup::Libc),
        ("openssh-server", ProtectedGroup::Secure),
        ("sshd", ProtectedGroup::Secure),
        ("ca-certificates", ProtectedGroup::Secure),
        ("apt", ProtectedGroup::PackageTools),
        ("fedora-release", ProtectedGroup::PackageTools),
        ("kernel-core", ProtectedGroup::Boot),
        ("linux-image-6.8.0-1-generic", ProtectedGroup::Boot),
        ("NetworkManager", ProtectedGroup::Network),
        ("firewalld", ProtectedGroup::Network),
        ("docker-ce-cli", ProtectedGroup::Runtime),
        ("containerd.io", ProtectedGroup::Runtime),
        ("openoxide-host", ProtectedGroup::Runtime),
    ] {
        assert_eq!(protection(name), Some(group), "{name}");
    }
}

#[test]
fn the_architecture_suffix_changes_nothing() {
    assert_eq!(protection("libc6:i386"), Some(ProtectedGroup::Libc));
}

#[test]
fn ordinary_packages_may_go() {
    for name in [
        "htop",
        "nginx",
        "libfoo",
        "bash-completion",
        "python3-requests",
        "tar-split",
        "sedutil",
    ] {
        assert_eq!(protection(name), None, "{name}");
    }
    // Refusing too much is the safe side.
    assert_eq!(protection("dockerize"), Some(ProtectedGroup::Runtime));
}
