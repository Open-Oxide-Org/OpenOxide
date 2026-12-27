use oxos::docker::DockerCli;
use oxos::docker::query::filter::ImageFilter;
use oxos::exec::script::IntoCommand;
use oxos::{
    DiskUsageCategory, DockerDiskUsage, parse_disk_usage_json, parse_disk_usage_table, parse_docker_size,
    parse_reclaimed_bytes,
};

const NDJSON: &str = r#"{"Active":"2","Reclaimable":"1.2GB (80%)","Size":"1.5GB","TotalCount":"5","Type":"Images"}
{"Active":"1","Reclaimable":"0B (0%)","Size":"12.5kB","TotalCount":"2","Type":"Containers"}
{"Active":"0","Reclaimable":"300MB (100%)","Size":"300MB","TotalCount":"3","Type":"Local Volumes"}
{"Active":"0","Reclaimable":"500MB","Size":"2GB","TotalCount":"41","Type":"Build Cache"}
"#;

fn category(
    total_count: u64,
    active_count: u64,
    size_bytes: u64,
    reclaimable_bytes: u64,
    reclaimable_percent: f64,
) -> DiskUsageCategory {
    DiskUsageCategory {
        total_count,
        active_count,
        size_bytes,
        reclaimable_bytes,
        reclaimable_percent,
    }
}

fn expected() -> DockerDiskUsage {
    DockerDiskUsage {
        images: category(5, 2, 1_500_000_000, 1_200_000_000, 80.0),
        containers: category(2, 1, 12_500, 0, 0.0),
        volumes: category(3, 0, 300_000_000, 300_000_000, 100.0),
        build_cache: category(41, 0, 2_000_000_000, 500_000_000, 25.0),
    }
}

#[test]
fn prune_commands_are_safe_by_default() {
    let cli = DockerCli::new_local();
    assert_eq!(cli.images().prune().build_str(), "docker image prune --force");
    assert_eq!(cli.containers().prune().build_str(), "docker container prune --force");
    assert_eq!(cli.volumes().prune().build_str(), "docker volume prune --force");
    assert_eq!(cli.networks().prune().build_str(), "docker network prune --force");
    assert_eq!(
        cli.system().build_cache_prune().build_str(),
        "docker builder prune --force"
    );
    assert_eq!(cli.system().prune().build_str(), "docker system prune --force");
}

#[test]
fn disabled_options_add_no_flags() {
    let cli = DockerCli::new_local();
    assert_eq!(cli.images().prune().all(false).print(), "docker image prune --force");
    assert_eq!(cli.volumes().prune().all(false).print(), "docker volume prune --force");
    assert_eq!(
        cli.system().prune().all(false).volumes(false).print(),
        "docker system prune --force"
    );
}

#[test]
fn prune_options_render_flags_and_until_filter() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.images().prune().all(true).until("24h").print(),
        "docker image prune --force --all --filter until=24h"
    );
    assert_eq!(
        cli.containers().prune().until("10m").print(),
        "docker container prune --force --filter until=10m"
    );
    assert_eq!(
        cli.networks().prune().until("1h30m").print(),
        "docker network prune --force --filter until=1h30m"
    );
    assert_eq!(
        cli.volumes().prune().all(true).print(),
        "docker volume prune --force --all"
    );
    assert_eq!(
        cli.system().build_cache_prune().all(true).until("72h").print(),
        "docker builder prune --force --all --filter until=72h"
    );
    assert_eq!(
        cli.system().prune().all(true).volumes(true).print(),
        "docker system prune --force --all --volumes"
    );
    assert_eq!(
        cli.system().prune().all(true).until("24h").print(),
        "docker system prune --force --all --filter until=24h"
    );
}

#[test]
fn last_until_wins_and_keeps_other_filters() {
    let cli = DockerCli::new_local();
    let command = cli
        .images()
        .prune()
        .filter(ImageFilter::label("app", "web"))
        .until("1h")
        .until("2h")
        .print();
    assert_eq!(
        command,
        "docker image prune --force --filter label=app=web --filter until=2h"
    );
}

#[test]
fn unsafe_values_are_shell_quoted() {
    let cli = DockerCli::new_local();
    assert_eq!(
        cli.images().prune().until("1h; rm -rf /").print(),
        "docker image prune --force --filter 'until=1h; rm -rf /'"
    );
    assert_eq!(
        cli.system().prune().until("$(id)'").print(),
        r#"docker system prune --force --filter 'until=$(id)'"'""#
    );
    assert_eq!(cli.system().df().print(), "docker system df --format '{{json .}}'");
}

#[tokio::test]
async fn system_prune_rejects_until_with_volumes_before_running_docker() {
    let cli = DockerCli::with_executable("/nonexistent/docker");
    let error = cli.system().prune().volumes(true).until("24h").run().await.unwrap_err();
    assert!(error.to_string().contains("--volumes"), "{error}");
}

#[test]
fn parses_multi_line_json() {
    let usage = parse_disk_usage_json(NDJSON).unwrap();
    assert_eq!(usage, expected());
    assert_eq!(usage.total_size_bytes(), 3_800_012_500);
    assert_eq!(usage.total_reclaimable_bytes(), 2_000_000_000);
}

#[test]
fn parses_json_array_and_single_line() {
    let array = format!("[{}]", NDJSON.trim().lines().collect::<Vec<_>>().join(","));
    assert_eq!(parse_disk_usage_json(&array), Some(expected()));

    let single = parse_disk_usage_json(NDJSON.lines().next().unwrap()).unwrap();
    assert_eq!(single.images, expected().images);
    assert_eq!(single.volumes, DiskUsageCategory::default());
}

#[test]
fn rejects_output_without_known_categories() {
    for output in ["", "json", "Cannot connect to the Docker daemon", r#"{"Type":"Other"}"#] {
        assert_eq!(parse_disk_usage_json(output), None, "{output}");
        assert_eq!(parse_disk_usage_table(output), None, "{output}");
    }
}

#[test]
fn parses_plain_table_from_older_docker() {
    let table = "\
TYPE            TOTAL     ACTIVE    SIZE      RECLAIMABLE
Images          5         2         1.5GB     1.2GB (80%)
Containers      2         1         12.5kB    0B (0%)
Local Volumes   3         0         300MB     300MB (100%)
Build Cache     41        0         2GB       500MB
";
    assert_eq!(parse_disk_usage_table(table), Some(expected()));
}

#[cfg(unix)]
#[tokio::test]
async fn system_df_falls_back_to_the_table_without_format_support() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let docker = dir.path().join("docker");
    std::fs::write(
        &docker,
        "#!/bin/sh\nif [ \"$3\" = --format ]; then echo 'unknown flag: --format' >&2; exit 125; fi\necho 'Images 5 2 1.5GB 1.2GB (80%)'\n",
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();

    let usage = DockerCli::with_executable(&docker).system().df().run().await.unwrap();
    assert_eq!(usage.images, expected().images);
}

#[test]
fn parses_every_docker_unit() {
    for (input, bytes) in [
        ("0B", 0),
        ("512B", 512),
        ("1kB", 1_000),
        ("1KB", 1_000),
        ("1KiB", 1_024),
        ("1.5MB", 1_500_000),
        ("1MiB", 1_048_576),
        ("2GB", 2_000_000_000),
        ("1.5GiB", 1_610_612_736),
        ("3TB", 3_000_000_000_000),
        ("1TiB", 1_099_511_627_776),
        (" 4 MB ", 4_000_000),
    ] {
        assert_eq!(parse_docker_size(input), Some(bytes), "{input}");
    }
    for input in ["", "12", "GB", "1.2.3MB", "-1MB", "5XB"] {
        assert_eq!(parse_docker_size(input), None, "{input}");
    }
}

#[test]
fn reads_reclaimed_bytes_from_prune_output() {
    let containers = "Deleted Containers:\n4a7f7eebae0f\n\nTotal reclaimed space: 212.6MB\n";
    assert_eq!(parse_reclaimed_bytes(containers), 212_600_000);
    assert_eq!(
        parse_reclaimed_bytes("ID\tRECLAIMABLE\tSIZE\nabc\ttrue\t1kB\nTotal:\t1.5GB\n"),
        1_500_000_000
    );
    assert_eq!(parse_reclaimed_bytes("Total reclaimed space: 0B"), 0);
    assert_eq!(parse_reclaimed_bytes("7.5MiB"), 7_864_320);
    assert_eq!(parse_reclaimed_bytes("Deleted Networks:\nweb\n"), 0);
    assert_eq!(parse_reclaimed_bytes(""), 0);
}
