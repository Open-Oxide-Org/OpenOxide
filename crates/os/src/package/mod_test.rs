use super::*;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, LocalExecutor};
use crate::service::{RUN_STATE, UnitState, parse_unit_state};

fn executor() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

fn name(text: &str) -> PackageName {
    PackageName::parse(text).unwrap()
}

const APT: &str = "apt-get '-o' 'Dpkg::Options::=--force-confdef' '-o' 'Dpkg::Options::=--force-confold' '-o' 'DPkg::Lock::Timeout=300'";

#[test]
fn hostile_and_ambiguous_names_are_refused() {
    for bad in [
        "",
        "foo;x",
        "$(x)",
        "`x`",
        "-y",
        "--force",
        "@group",
        "/tmp/a.rpm",
        "./a.deb",
        "a b",
        "a*",
        "foo-",
        "a:",
        "a:b:c",
        "a|b",
        "a\nb",
    ] {
        assert!(PackageName::parse(bad).is_none(), "{bad:?}");
    }
    for good in [
        "g++",
        "libssl3",
        "python3.12",
        "NetworkManager",
        "linux-image-6.8.0-1-amd64",
        "libc6:i386",
    ] {
        assert!(PackageName::parse(good).is_some(), "{good:?}");
    }
    assert_eq!(name("libc6:i386").base(), "libc6");
}

#[test]
fn apt_mutations_are_unattended_and_never_remove_by_accident() {
    let executor = executor();
    let cli = crate::OsCli::new(&executor);
    let packages = cli.package_api();

    let refresh = packages.refresh_index(PackageManager::Apt).unwrap();
    assert_eq!(refresh.build_str(), format!("{APT} 'update'"));
    assert_eq!(
        refresh.env(),
        [("DEBIAN_FRONTEND", "noninteractive"), ("NEEDRESTART_MODE", "l")]
    );
    assert_eq!(
        packages
            .upgrade_all()
            .manager(PackageManager::Apt)
            .command()
            .unwrap()
            .build_str(),
        format!("{APT} 'upgrade' '-y'")
    );
    assert_eq!(
        packages
            .upgrade(vec![name("curl"), name("g++")])
            .command(PackageManager::Apt)
            .unwrap()
            .build_str(),
        format!("{APT} 'install' '--only-upgrade' '--no-remove' '-y' 'curl' 'g++'")
    );
    let install = cli.package("curl").install().manager(PackageManager::Apt).no_remove();
    assert_eq!(
        install.command().unwrap().build_str(),
        format!("{APT} 'install' '-y' '--no-remove' 'curl'")
    );
    let remove = cli
        .package("curl")
        .remove()
        .manager(PackageManager::Apt)
        .no_autoremove();
    assert_eq!(
        remove.command().unwrap().build_str(),
        format!("{APT} 'remove' '-y' 'curl'")
    );
    assert!(packages.upgrade_security(PackageManager::Apt).is_none());
}

#[test]
fn dnf_mutations_never_erase_or_autoremove() {
    let executor = executor();
    let cli = crate::OsCli::new(&executor);
    let packages = cli.package_api();
    let dnf = PackageManager::Dnf;

    assert_eq!(
        packages.refresh_index(dnf).unwrap().build_str(),
        "dnf 'makecache' '--refresh'"
    );
    assert_eq!(
        packages.upgrade_security(dnf).unwrap().build_str(),
        "dnf 'upgrade' '--security' '-y'"
    );
    assert_eq!(
        packages.upgrade(vec![name("bash")]).command(dnf).unwrap().build_str(),
        "dnf 'upgrade' '-y' 'bash'"
    );
    assert_eq!(
        cli.package("htop")
            .install()
            .manager(dnf)
            .no_remove()
            .command()
            .unwrap()
            .build_str(),
        "dnf 'install' '-y' 'htop'"
    );
    assert_eq!(
        cli.package("htop")
            .remove()
            .manager(dnf)
            .no_autoremove()
            .command()
            .unwrap()
            .build_str(),
        "dnf 'remove' '-y' '--setopt=clean_requirements_on_remove=False' 'htop'"
    );
    assert!(packages.upgrade(Vec::new()).command(dnf).is_none());
    assert!(packages.refresh_index(PackageManager::Pacman).is_none());
}

#[test]
fn queries_are_read_only_commands() {
    let executor = executor();
    let cli = crate::OsCli::new(&executor);
    let packages = cli.package_api();

    assert_eq!(
        packages.preview_remove(PackageManager::Apt, name("curl")).build_str(),
        "apt-get '-s' 'remove' 'curl'"
    );
    assert_eq!(
        packages.preview_remove(PackageManager::Dnf, name("curl")).build_str(),
        "rpm '-e' '--test' 'curl'"
    );
    assert_eq!(
        packages.list_security(PackageManager::Dnf).build_str(),
        r#"dnf '-q' 'repoquery' '--upgrades' '--security' '--qf' "%{name}\\n""#
    );
    assert!(
        packages
            .list_installed()
            .manager(PackageManager::Apt)
            .fields()
            .build_str()
            .starts_with("dpkg-query '-W' '-f=${db:Status-Abbrev}")
    );
}

#[test]
fn only_known_distributions_may_be_changed() {
    for (release, manager) in [
        ("ID=ubuntu\nID_LIKE=debian\n", Some(PackageManager::Apt)),
        ("ID=debian\n", Some(PackageManager::Apt)),
        ("ID=fedora\n", Some(PackageManager::Dnf)),
        (
            "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n",
            Some(PackageManager::Dnf),
        ),
        ("ID=alpine\n", None),
        ("ID=arch\n", None),
        ("", None),
    ] {
        assert_eq!(manager_for_release(release), manager, "{release:?}");
    }
}

#[test]
fn listings_and_previews_are_parsed() {
    let apt = "ii \tbash\t5.1-6ubuntu1\tamd64\nrc \told\t1.0\tamd64\n";
    assert_eq!(parse_installed(PackageManager::Apt, apt).len(), 1);
    let rpm = "bash\t5.2.26-3.fc40\tx86_64\n";
    assert_eq!(parse_installed(PackageManager::Dnf, rpm)[0].version, "5.2.26-3.fc40");
    let preview = "Reading package lists...\nRemv curl [7.81]\nRemv openssh-server [8.9] [x]\nInst foo (1)\n";
    assert_eq!(parse_apt_removals(preview), ["curl", "openssh-server"]);
    let upgradable = "openssl/jammy-updates,jammy-security 3.0.2 amd64\nvim/jammy-updates 8.2 amd64\n";
    assert_eq!(parse_security(PackageManager::Apt, upgradable), ["openssl"]);
}

#[test]
fn a_finished_unit_reports_its_exit() {
    assert_eq!(RUN_STATE.len(), 5);
    let running = "LoadState=loaded\nActiveState=active\nSubState=running\n";
    assert_eq!(parse_unit_state(running), UnitState::Running);
    let done = "LoadState=loaded\nActiveState=active\nSubState=exited\nResult=success\nExecMainStatus=0\n";
    assert_eq!(
        parse_unit_state(done),
        UnitState::Finished {
            exit_code: 0,
            success: true
        }
    );
    let failed = "LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=exit-code\nExecMainStatus=100\n";
    assert_eq!(
        parse_unit_state(failed),
        UnitState::Finished {
            exit_code: 100,
            success: false
        }
    );
    assert_eq!(parse_unit_state("LoadState=not-found\n"), UnitState::Missing);
}
