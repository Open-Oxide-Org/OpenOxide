use oxos::OsCli;
use oxos::exec::script::IntoCommand;
use oxos::exec::{CommandExecutor, LocalExecutor};
use oxos::package::{MAX_CANDIDATES, PackageManager, PackageQuery, parse_matches};

fn query(text: &str) -> PackageQuery {
    PackageQuery::parse(text).unwrap()
}

fn names(manager: PackageManager, output: &str, wanted: &str) -> Vec<String> {
    parse_matches(manager, output, &query(wanted))
        .into_iter()
        .map(|package| package.name)
        .collect()
}

#[test]
fn only_parts_of_package_names_are_searched_for() {
    let long = "a".repeat(65);
    for bad in [
        "",
        "h",
        "-y",
        "--installed",
        "ht op",
        "a;b",
        "$(x)",
        "ng*",
        "a|b",
        "a/b",
        "a\nb",
        &long,
    ] {
        assert!(PackageQuery::parse(bad).is_none(), "{bad:?}");
    }
    for good in ["ht", " htop ", "g++", "python3.12", "lib_x-1"] {
        assert!(PackageQuery::parse(good).is_some(), "{good:?}");
    }
}

#[test]
fn each_manager_searches_names_with_the_query_as_text() {
    let executor = CommandExecutor::Local(LocalExecutor::new());
    let cli = OsCli::new(&executor);
    let command = |manager| cli.package_api().matches(manager, query("g++")).command();

    let (program, args) = command(PackageManager::Apt).unwrap();
    assert_eq!((program, args.last().unwrap().as_str()), ("apt-cache", r"g\+\+"));
    assert_eq!(command(PackageManager::Dnf).unwrap().1.last().unwrap(), "*g++*");
    assert_eq!(command(PackageManager::Apk).unwrap().0, "apk");
    assert!(command(PackageManager::Pacman).is_none());
    let apt = cli.package_api().matches(PackageManager::Apt, query("htop"));
    assert_eq!(apt.build_str(), "apt-cache 'search' '--names-only' '--' 'htop'");
}

#[test]
fn exact_and_prefix_matches_come_first() {
    let apt = "aha - ANSI to HTML\nlibhtop-dev - headers\nhtop-extra - extras\nhtop - process viewer\n";
    assert_eq!(
        names(PackageManager::Apt, apt, "htop"),
        ["htop", "htop-extra", "libhtop-dev"]
    );
    assert_eq!(
        parse_matches(PackageManager::Apt, apt, &query("htop"))[0].summary,
        "process viewer"
    );
}

#[test]
fn dnf_and_apk_lines_are_read_once_each() {
    let dnf = "nginx\tA web server\n\nnginx\tA web server\nnginx-core\tCore\n";
    assert_eq!(names(PackageManager::Dnf, dnf, "nginx"), ["nginx", "nginx-core"]);
    let apk = "nginx-1.26.2-r0 - HTTP server\nnginx-mod-http-geoip-1.26.2-r0 - module\n";
    assert_eq!(
        names(PackageManager::Apk, apk, "nginx"),
        ["nginx", "nginx-mod-http-geoip"]
    );
}

#[test]
fn the_list_is_capped_without_losing_the_exact_match() {
    let apt: String = (0..100)
        .map(|n| format!("lib{n} - x\n"))
        .chain(["lib - y\n".into()])
        .collect();
    let found = names(PackageManager::Apt, &apt, "lib");
    assert_eq!(found.len(), MAX_CANDIDATES);
    assert_eq!(found[0], "lib");
}
