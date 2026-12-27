//! The listing, inspect, disk-usage and stats builders behind a server's Docker inventory.

use oxos::docker::*;
use oxos::exec::script::IntoCommand;

#[test]
fn listings_can_ask_for_full_ids() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.images().list().all().no_trunc().print(),
        "docker image ls --format '{{json .}}' --all --no-trunc"
    );
    assert_eq!(
        cli.networks().list().no_trunc().print(),
        "docker network ls --format '{{json .}}' --no-trunc"
    );
}

#[test]
fn several_objects_are_inspected_in_one_command() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.networks().inspect_cmd("a").networks(["b", "c"]).build_str(),
        "docker network inspect a b c"
    );
    assert_eq!(
        cli.volumes().inspect_cmd("a").volumes(["b", "c"]).build_str(),
        "docker volume inspect a b c"
    );
}

#[test]
fn verbose_disk_usage_keeps_the_json_format() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.system().df().verbose().print(),
        "docker system df --verbose --format '{{json .}}'"
    );
}

#[tokio::test]
async fn the_engine_api_refuses_to_drop_targets() {
    let cli = DockerCli::new_local();
    let networks = cli.networks().inspect_cmd("a").networks(["b"]).api().list().await;
    assert!(networks.unwrap_err().to_string().contains("remove .api()"));
    let stats = cli.containers().stats("a").containers(["b"]).api().list().await;
    assert!(stats.unwrap_err().to_string().contains("remove .api()"));
}

/// A `docker` that prints a fixed reply, whatever it is asked.
#[cfg(unix)]
fn replying(reply: &str) -> (tempfile::TempDir, DockerCli) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let docker = dir.path().join("docker");
    std::fs::write(&docker, format!("#!/bin/sh\ncat <<'REPLY'\n{reply}\nREPLY\n")).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cli = DockerCli::with_executable(docker.to_str().unwrap());
    (dir, cli)
}

#[cfg(unix)]
#[tokio::test]
async fn network_inspect_decodes_every_network() {
    let (_dir, cli) = replying(
        r#"[
  {"Id":"1","Name":"a","IPAM":{"Config":[{"Subnet":"10.0.0.0/24"}]}},
  {"Id":"2","Name":"b","Options":null}
]"#,
    );
    let networks = cli.networks().inspect_cmd("a").networks(["b"]).list().await.unwrap();
    assert_eq!(networks.len(), 2);
    assert_eq!(networks[0].ipam["Config"][0]["Subnet"], "10.0.0.0/24");
    assert_eq!(networks[1].name, "b");
}

#[cfg(unix)]
#[tokio::test]
async fn volume_inspect_decodes_driver_options() {
    let (_dir, cli) = replying(
        r#"[
  {"Name":"plain","Driver":"local","Options":null},
  {"Name":"nfs","Driver":"local","Options":{"type":"nfs","device":":/srv"}}
]"#,
    );
    let volumes = cli
        .volumes()
        .inspect_cmd("plain")
        .volumes(["nfs"])
        .list()
        .await
        .unwrap();
    assert!(volumes[0].options.is_empty());
    assert_eq!(volumes[1].options["type"], "nfs");
}

#[cfg(unix)]
#[tokio::test]
async fn verbose_disk_usage_decodes_each_object() {
    let (_dir, cli) = replying(concat!(
        r#"{"Images":[{"ID":"sha256:ab","Repository":"redis","Size":"224MB","UniqueSize":"0B","Containers":"1"}],"#,
        r#""Containers":[{"ID":"c1","Names":"web","Size":"0B","Platform":null}],"#,
        r#""Volumes":[{"Name":"data","Links":"1","Size":"1.5GB"},{"Name":"remote","Links":"0","Size":"N/A"}],"#,
        r#""BuildCache":null}"#,
    ));
    let usage = cli.system().df().verbose().run().await.unwrap();
    assert_eq!(usage.images[0].id, "sha256:ab");
    assert_eq!(usage.containers[0].names, "web");
    assert_eq!(parse_docker_size(&usage.volumes[0].size), Some(1_500_000_000));
    assert_eq!(parse_docker_size(&usage.volumes[1].size), None);
    assert!(usage.build_cache.is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn other_output_is_not_an_empty_disk_report() {
    for reply in [r#"{"Type":"Images","Size":"1GB"}"#, "json", ""] {
        let (_dir, cli) = replying(reply);
        assert!(cli.system().df().verbose().run().await.is_err(), "{reply}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn stats_rows_parse_cpu_and_memory() {
    let (_dir, cli) = replying(concat!(
        r#"{"ID":"a1","Name":"web","CPUPerc":"142.50%","MemUsage":"75.5MiB / 512MiB","PIDs":"59"}"#,
        "\n",
        r#"{"ID":"b2","Name":"stopped","CPUPerc":"--","MemUsage":"-- / --","PIDs":"--"}"#,
    ));
    let rows = cli.containers().stats("a1").containers(["b2"]).list().await.unwrap();
    assert_eq!(rows[0].cpu_percent(), Some(142.5));
    assert_eq!(rows[0].memory_used_bytes(), Some(79_167_488));
    assert_eq!(rows[0].memory_limit_bytes(), Some(512 << 20));
    assert_eq!(rows[1].cpu_percent(), None);
    assert_eq!(rows[1].memory_used_bytes(), None);
    assert_eq!(rows[1].memory_limit_bytes(), None);
}

#[cfg(unix)]
#[tokio::test]
async fn a_stats_listing_never_streams() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let docker = dir.path().join("docker");
    let script = "#!/bin/sh\nprintf '{\"Name\":\"%s\"}\\n' \"$*\"\n";
    std::fs::write(&docker, script).unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let cli = DockerCli::with_executable(docker.to_str().unwrap());

    let containers = cli.containers();
    for stats in [containers.stats("a"), containers.stats("a").no_stream()] {
        let rows = stats.list().await.unwrap();
        assert_eq!(rows[0].name, "container stats --format {{json .}} --no-stream a");
    }
}
