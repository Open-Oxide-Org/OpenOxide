use std::collections::BTreeMap;
use std::path::PathBuf;

use app::models::{DeployMode, Project, Service, ServiceKind, User};
use app::services::deploy::swarm::render::{
    Mount, RenderInput, RenderOverrides, SecretRef, pinned_image, render, render_with, stack_name,
};
use app::services::deploy::swarm::settings::{Context, SwarmSettings, TargetNode};
use app::services::deploy::{apply_options, plan_deploy};
use laravel::model::{create, update};
use laravel::testing::prelude::*;
use serde_json::json;

const DIGEST: &str = "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn input<'a>() -> RenderInput<'a> {
    RenderInput {
        service_id: 42,
        image: "nginx:1.27",
        image_digest: None,
        replicas: 2,
        command: Vec::new(),
        environment: BTreeMap::new(),
        secrets: Vec::new(),
        mounts: Vec::new(),
        first_deploy_node: None,
        context: Context::default(),
    }
}

fn settings(value: serde_json::Value) -> SwarmSettings {
    serde_json::from_value(value).unwrap()
}

fn yaml(input: &RenderInput, settings: &SwarmSettings) -> String {
    render(input, settings).expect("render").yaml
}

/// Compares against `tests/fixtures/swarm/{name}.golden`; set `UPDATE_SWARM_FIXTURES=1` to rewrite.
fn assert_golden(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/swarm/{name}.golden"));
    if std::env::var_os("UPDATE_SWARM_FIXTURES").is_some() {
        std::fs::write(&path, actual).unwrap();
    }
    let expected = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing fixture {name}.golden"));
    assert_eq!(actual, expected, "fixture {name}.golden drifted");
}

fn parsed(yaml: &str) -> serde_yaml_ng::Value {
    serde_yaml_ng::from_str(yaml).expect("valid yaml")
}

#[test]
fn minimal_service_matches_golden() {
    assert_golden("minimal", &yaml(&input(), &SwarmSettings::default()));
}

#[test]
fn registry_digest_pins_the_image() {
    let mut input = input();
    input.image = "registry.example.com:5000/team/app:v3";
    input.image_digest = Some(DIGEST);
    let out = yaml(&input, &SwarmSettings::default());
    assert!(
        out.contains(&format!("image: registry.example.com:5000/team/app@{DIGEST}")),
        "{out}"
    );
    assert_golden("digest", &out);
}

#[test]
fn pinned_image_handles_tags_ports_and_digests() {
    assert_eq!(pinned_image("nginx", Some(DIGEST)).unwrap(), format!("nginx@{DIGEST}"));
    assert_eq!(
        pinned_image("nginx:1", Some(DIGEST)).unwrap(),
        format!("nginx@{DIGEST}")
    );
    assert_eq!(
        pinned_image("host:5000/a", Some(DIGEST)).unwrap(),
        format!("host:5000/a@{DIGEST}")
    );
    assert_eq!(
        pinned_image("a@sha256:old", Some(DIGEST)).unwrap(),
        format!("a@{DIGEST}")
    );
    assert_eq!(pinned_image("nginx:1", None).unwrap(), "nginx:1");
    assert!(pinned_image("nginx", Some("sha256:short")).is_err());
    assert!(pinned_image("", None).is_err());
}

#[test]
fn rendering_is_deterministic() {
    let mut input = input();
    input.environment = BTreeMap::from([("Z".into(), "1".into()), ("A".into(), "2".into())]);
    let settings = settings(
        json!({"labels": {"z": "1", "a": "2"}, "networks": [{"Target": "b", "Aliases": ["y", "x"]}, {"Target": "a"}]}),
    );
    let first = yaml(&input, &settings);
    assert_eq!(first, yaml(&input, &settings));
    assert!(first.find("A:").unwrap() < first.find("Z:").unwrap());
    assert!(first.find("a: '2'").or(first.find("a: \"2\"")).unwrap() < first.find("z:").unwrap());
}

#[test]
fn default_network_alias_and_dokploy_defaults() {
    let doc = parsed(&yaml(&input(), &SwarmSettings::default()));
    let app = &doc["services"]["app"];
    assert_eq!(doc["version"], "3.8");
    assert_eq!(app["networks"]["openoxide-swarm"]["aliases"][0], "openoxide-svc-42");
    assert_eq!(stack_name(42), "openoxide-svc-42");
    assert_eq!(doc["networks"]["openoxide-swarm"]["external"], true);
    assert_eq!(app["deploy"]["update_config"]["order"], "start-first");
    assert_eq!(app["deploy"]["update_config"]["failure_action"], "rollback");
    assert_eq!(app["deploy"]["update_config"]["parallelism"], 1);
    assert_eq!(app["deploy"]["rollback_config"]["order"], "start-first");
    assert_eq!(app["deploy"]["replicas"], 2);
    assert_eq!(app["labels"]["openoxide.service_id"], "42");
}

#[test]
fn services_with_local_data_stop_the_old_task_first() {
    let orders = |input: &RenderInput| {
        let doc = parsed(&yaml(input, &SwarmSettings::default()));
        let deploy = doc["services"]["app"]["deploy"].clone();
        ["update_config", "rollback_config"].map(|section| deploy[section]["order"].as_str().unwrap().to_owned())
    };
    let mut mounted = input();
    mounted.mounts = vec![Mount::Bind {
        source: "/srv/data".into(),
        target: "/data".into(),
        read_only: false,
    }];
    assert_eq!(orders(&mounted), ["stop-first", "stop-first"]);

    let mut database = input();
    database.context.is_database = true;
    assert_eq!(orders(&database), ["stop-first", "stop-first"]);

    let mut configured = input();
    configured.mounts = vec![Mount::Config {
        docker_name: "conf".into(),
        target: "/etc/app.conf".into(),
    }];
    assert_eq!(orders(&configured), ["start-first", "start-first"]);
}

#[test]
fn explicit_update_config_replaces_defaults() {
    let out = yaml(
        &input(),
        &settings(json!({"update_config": {"Order": "stop-first", "Delay": 10_000_000_000u64}})),
    );
    let doc = parsed(&out);
    let update = &doc["services"]["app"]["deploy"]["update_config"];
    assert_eq!(update["order"], "stop-first");
    assert_eq!(update["delay"], "10s");
    assert!(update["failure_action"].is_null());
}

#[test]
fn detach_default_network_drops_openoxide_swarm() {
    let doc = parsed(&yaml(
        &input(),
        &settings(json!({"detach_default_network": true, "networks": [{"Target": "backend", "Aliases": ["api"]}]})),
    ));
    assert!(doc["networks"]["openoxide-swarm"].is_null());
    assert_eq!(doc["services"]["app"]["networks"]["backend"]["aliases"][0], "api");
}

#[test]
fn mounts_without_placement_pin_to_the_first_deploy_node() {
    let mut input = input();
    input.mounts = vec![Mount::Volume {
        name: "data".into(),
        target: "/var/lib/data".into(),
        read_only: false,
    }];
    input.first_deploy_node = Some("node-a");
    let rendered = render(&input, &SwarmSettings::default()).unwrap();
    let doc = parsed(&rendered.yaml);
    assert_eq!(
        doc["services"]["app"]["deploy"]["placement"]["constraints"][0],
        "node.hostname == node-a"
    );
    assert_eq!(rendered.warnings.len(), 1);
    assert_golden("database_pinned", &rendered.yaml);
}

#[test]
fn mounts_without_any_known_node_fall_back_to_manager() {
    let mut input = input();
    input.mounts = vec![Mount::Bind {
        source: "/srv/x".into(),
        target: "/x".into(),
        read_only: true,
    }];
    let doc = parsed(&yaml(&input, &SwarmSettings::default()));
    assert_eq!(
        doc["services"]["app"]["deploy"]["placement"]["constraints"][0],
        "node.role == manager"
    );
}

#[test]
fn explicit_placement_disables_auto_pinning() {
    let mut input = input();
    input.mounts = vec![Mount::Volume {
        name: "data".into(),
        target: "/d".into(),
        read_only: false,
    }];
    input.first_deploy_node = Some("node-a");
    let out = yaml(
        &input,
        &settings(json!({"placement": {"Constraints": ["node.role==worker"]}})),
    );
    assert!(out.contains("node.role == worker"));
    assert!(!out.contains("node-a"));
}

#[test]
fn settings_pinned_node_beats_first_deploy_node_and_config_mounts_do_not_pin() {
    let mut input = input();
    input.mounts = vec![Mount::Volume {
        name: "d".into(),
        target: "/d".into(),
        read_only: false,
    }];
    input.first_deploy_node = Some("node-a");
    assert!(yaml(&input, &settings(json!({"pinned_node": "node-b"}))).contains("node.hostname == node-b"));

    input.mounts = vec![Mount::Config {
        docker_name: "openoxide-cfg-1".into(),
        target: "/etc/app.conf".into(),
    }];
    input.first_deploy_node = None;
    let out = yaml(&input, &SwarmSettings::default());
    assert!(!out.contains("placement"));
    let doc = parsed(&out);
    assert_eq!(doc["configs"]["openoxide-cfg-1"]["external"], true);
    assert_eq!(doc["services"]["app"]["configs"][0]["target"], "/etc/app.conf");
}

#[test]
fn secrets_are_references_never_values() {
    let mut input = input();
    input.secrets = vec![SecretRef {
        name: "DB_PASSWORD".into(),
        docker_name: "openoxide-svc-42-db_password".into(),
    }];
    // A caller slip: the same name arrives as plaintext too. It must not reach the YAML.
    input.environment = BTreeMap::from([
        ("DB_PASSWORD".into(), "hunter2-sentinel".into()),
        ("MODE".into(), "prod".into()),
    ]);
    let out = yaml(&input, &SwarmSettings::default());
    assert!(!out.contains("hunter2-sentinel"), "{out}");
    let doc = parsed(&out);
    assert_eq!(
        doc["services"]["app"]["secrets"][0]["source"],
        "openoxide-svc-42-db_password"
    );
    assert_eq!(doc["services"]["app"]["secrets"][0]["target"], "DB_PASSWORD");
    assert_eq!(doc["secrets"]["openoxide-svc-42-db_password"]["external"], true);
    assert_eq!(doc["services"]["app"]["environment"]["MODE"], "prod");
    assert!(doc["services"]["app"]["environment"]["DB_PASSWORD"].is_null());
}

#[test]
fn dollars_are_escaped_for_stack_interpolation() {
    let mut input = input();
    input.environment = BTreeMap::from([("PRICE".into(), "$5".into())]);
    input.command = vec!["echo".into(), "$HOME".into()];
    let doc = parsed(&yaml(&input, &settings(json!({"labels": {"k": "a$b"}}))));
    assert_eq!(doc["services"]["app"]["environment"]["PRICE"], "$$5");
    assert_eq!(doc["services"]["app"]["command"][1], "$$HOME");
    assert_eq!(doc["services"]["app"]["deploy"]["labels"]["k"], "a$$b");
}

#[test]
fn dnsrr_with_ingress_ports_is_rejected_but_host_mode_renders() {
    let bad =
        settings(json!({"endpoint_spec": {"Mode": "dnsrr", "Ports": [{"TargetPort": 80, "PublishedPort": 8080}]}}));
    assert!(render(&input(), &bad).is_err());
    let good = settings(
        json!({"endpoint_spec": {"Mode": "dnsrr", "Ports": [{"TargetPort": 80, "PublishedPort": 8080, "PublishMode": "host"}]}}),
    );
    let doc = parsed(&yaml(&input(), &good));
    assert_eq!(doc["services"]["app"]["deploy"]["endpoint_mode"], "dnsrr");
    assert_eq!(doc["services"]["app"]["ports"][0]["mode"], "host");
    assert_eq!(doc["services"]["app"]["ports"][0]["published"], 8080);
}

#[test]
fn global_mode_omits_replicas() {
    let out = yaml(&input(), &settings(json!({"mode": {"Global": {}}})));
    let doc = parsed(&out);
    assert_eq!(doc["services"]["app"]["deploy"]["mode"], "global");
    assert!(doc["services"]["app"]["deploy"]["replicas"].is_null());
    assert_golden("global", &out);
}

#[test]
fn replicated_job_forces_no_restart_and_renders_its_count() {
    let rendered = render(
        &input(),
        &settings(json!({"mode": {"ReplicatedJob": {"MaxConcurrent": 2, "TotalCompletions": 2}}})),
    )
    .unwrap();
    let doc = parsed(&rendered.yaml);
    assert_eq!(doc["services"]["app"]["deploy"]["mode"], "replicated-job");
    assert_eq!(doc["services"]["app"]["deploy"]["replicas"], 2);
    assert_eq!(doc["services"]["app"]["deploy"]["restart_policy"]["condition"], "none");
    assert!(doc["services"]["app"]["ports"].is_null());
    assert_golden("replicated_job", &rendered.yaml);
}

#[test]
fn a_job_count_alone_sets_the_replicas_and_differing_counts_are_rejected() {
    let total = settings(json!({"mode": {"ReplicatedJob": {"TotalCompletions": 9}}}));
    assert_eq!(
        parsed(&yaml(&input(), &total))["services"]["app"]["deploy"]["replicas"],
        9
    );
    let differing = settings(json!({"mode": {"ReplicatedJob": {"MaxConcurrent": 2, "TotalCompletions": 9}}}));
    let errors = render(&input(), &differing).unwrap_err();
    assert_eq!(errors[0].field, "mode.ReplicatedJob");
}

fn host_port(extra: serde_json::Value) -> SwarmSettings {
    let mut value =
        json!({"endpoint_spec": {"Ports": [{"TargetPort": 80, "PublishedPort": 8080, "PublishMode": "host"}]}});
    value
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    settings(value)
}

#[test]
fn a_host_port_on_one_node_stops_the_old_task_first() {
    let rendered = render_with(&input(), &host_port(json!({})), &targeting(None)).unwrap();
    let doc = parsed(&rendered.yaml);
    assert_eq!(doc["services"]["app"]["deploy"]["update_config"]["order"], "stop-first");
    assert_eq!(
        doc["services"]["app"]["deploy"]["rollback_config"]["order"],
        "stop-first"
    );
    assert_eq!(rendered.warnings.len(), 1);

    let explicit = host_port(json!({"update_config": {"Order": "start-first"}}));
    let rendered = render_with(&input(), &explicit, &targeting(None)).unwrap();
    assert!(rendered.warnings[0].starts_with("start-first cannot work"));

    let unpinned = render(&input(), &host_port(json!({}))).unwrap();
    assert!(unpinned.warnings.is_empty());
    assert_eq!(
        parsed(&unpinned.yaml)["services"]["app"]["deploy"]["update_config"]["order"],
        "start-first"
    );
}

#[test]
fn job_with_ports_or_restart_is_rejected() {
    let ports = settings(
        json!({"mode": {"GlobalJob": {}}, "endpoint_spec": {"Ports": [{"TargetPort": 80, "PublishMode": "host"}]}}),
    );
    assert!(render(&input(), &ports).is_err());
    let restart = settings(json!({"mode": {"GlobalJob": {}}, "restart_policy": {"Condition": "any"}}));
    assert!(render(&input(), &restart).is_err());
}

#[test]
fn database_cannot_render_global() {
    let mut input = input();
    input.context.is_database = true;
    assert!(render(&input, &settings(json!({"mode": {"Global": {}}}))).is_err());
}

#[test]
fn placement_with_preferences_matches_golden() {
    let settings = settings(json!({"placement": {
        "Constraints": ["node.role==worker", "node.labels.zone!=a"],
        "Preferences": [{"Spread": {"SpreadDescriptor": "node.labels.zone"}}],
        "MaxReplicas": 1,
        "Platforms": [{"Architecture": "amd64", "OS": "linux"}],
    }}));
    assert_golden("placement", &yaml(&input(), &settings));
}

#[test]
fn full_option_set_matches_golden() {
    let mut input = input();
    input.command = vec!["serve".into(), "--port=8080".into()];
    input.environment = BTreeMap::from([("RUST_LOG".into(), "info".into())]);
    let settings = settings(json!({
        "mode": {"Replicated": {"Replicas": 4}},
        "placement": {"Constraints": ["node.role==worker"], "MaxReplicas": 2},
        "update_config": {"Parallelism": 2, "Delay": 10_000_000_000u64, "FailureAction": "pause", "Monitor": 90_000_000_000u64, "MaxFailureRatio": 0.25, "Order": "stop-first"},
        "rollback_config": {"Parallelism": 0, "Order": "stop-first"},
        "restart_policy": {"Condition": "on-failure", "Delay": 5_000_000_000u64, "MaxAttempts": 3, "Window": 120_000_000_000u64},
        "healthcheck": {"Test": ["CMD-SHELL", "curl -f localhost || exit 1"], "Interval": 30_000_000_000u64, "Timeout": 5_000_000_000u64, "StartPeriod": 60_000_000_000u64, "Retries": 3},
        "labels": {"team": "core"},
        "networks": [{"Target": "backend", "Aliases": ["api"], "DriverOpts": {"encrypted": "true"}}],
        "stop_grace_period": 45_000_000_000u64,
        "endpoint_spec": {"Mode": "vip", "Ports": [{"TargetPort": 8080, "PublishedPort": 9090, "Protocol": "tcp", "PublishMode": "ingress"}]},
        "log_driver": {"Name": "json-file", "Options": {"max-size": "10m"}},
        "ulimits": [{"Name": "nofile", "Soft": 1024, "Hard": 4096}],
        "resources": {"Limits": {"NanoCPUs": 1_500_000_000u64, "MemoryBytes": 536_870_912u64}, "Reservations": {"NanoCPUs": 250_000_000u64, "MemoryBytes": 134_217_728u64}},
    }));
    let rendered = render(&input, &settings).unwrap();
    assert!(rendered.warnings.iter().any(|warning| warning.contains("are ignored")));
    let doc = parsed(&rendered.yaml);
    assert_eq!(doc["services"]["app"]["deploy"]["resources"]["limits"]["cpus"], "1.5");
    assert_eq!(
        doc["services"]["app"]["deploy"]["resources"]["reservations"]["cpus"],
        "0.25"
    );
    assert_eq!(doc["services"]["app"]["stop_grace_period"], "45s");
    assert_eq!(doc["services"]["app"]["deploy"]["update_config"]["monitor"], "1m30s");
    assert_eq!(doc["services"]["app"]["ulimits"]["nofile"]["hard"], 4096);
    assert_eq!(doc["services"]["app"]["healthcheck"]["start_period"], "1m");
    assert_golden("full", &rendered.yaml);
}

#[test]
fn healthcheck_none_renders_disable() {
    let doc = parsed(&yaml(&input(), &settings(json!({"healthcheck": {"Test": ["NONE"]}}))));
    assert_eq!(doc["services"]["app"]["healthcheck"]["disable"], true);
}

#[test]
fn invalid_settings_and_digest_surface_field_errors() {
    let errors = render(&input(), &settings(json!({"labels": {"openoxide.x": "1"}}))).unwrap_err();
    assert_eq!(errors[0].field, "labels");
    let mut bad = input();
    bad.image_digest = Some("nope");
    assert_eq!(render(&bad, &SwarmSettings::default()).unwrap_err()[0].field, "image");
}

#[test]
fn resource_limits_and_reservations_render_as_strings() {
    let resources = json!({"resources": {
        "Limits": {"NanoCPUs": 2_000_000_000u64, "MemoryBytes": 1_073_741_824u64},
        "Reservations": {"NanoCPUs": 500_000_000u64, "MemoryBytes": 6_291_457u64},
    }});
    for image in ["nginx:1.27", "postgres:16"] {
        let mut input = input();
        input.image = image;
        let doc = parsed(&yaml(&input, &settings(resources.clone())));
        let deploy = &doc["services"]["app"]["deploy"]["resources"];
        assert_eq!(deploy["limits"]["cpus"], "2");
        assert_eq!(deploy["limits"]["memory"], "1g");
        assert_eq!(deploy["reservations"]["cpus"], "0.5");
        assert_eq!(deploy["reservations"]["memory"], "6291457b");
    }
}

#[test]
fn memory_uses_the_largest_exact_unit() {
    let memory = |bytes: u64| {
        let doc = parsed(&yaml(
            &input(),
            &settings(json!({"resources": {"Limits": {"MemoryBytes": bytes}}})),
        ));
        doc["services"]["app"]["deploy"]["resources"]["limits"]["memory"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(memory(536_870_912), "512m");
    assert_eq!(memory(6_291_456), "6m");
    assert_eq!(memory(6_291_500), "6291500b");
}

#[test]
fn a_named_volume_is_declared_at_the_top_level_and_a_bind_mount_is_not() {
    let mut input = input();
    input.mounts = vec![
        Mount::Volume {
            name: "redis-data".into(),
            target: "/data".into(),
            read_only: false,
        },
        Mount::Bind {
            source: "/srv/x".into(),
            target: "/x".into(),
            read_only: false,
        },
    ];
    let doc = parsed(&yaml(&input, &SwarmSettings::default()));

    assert_eq!(doc["volumes"]["redis-data"]["name"], "redis-data");
    assert_eq!(doc["volumes"].as_mapping().unwrap().len(), 1);

    input.mounts.clear();
    assert!(parsed(&yaml(&input, &SwarmSettings::default()))["volumes"].is_null());
}

fn volume() -> Mount {
    Mount::Volume {
        name: "data".into(),
        target: "/data".into(),
        read_only: false,
    }
}

fn targeting(hostname: Option<&str>) -> RenderOverrides {
    let target = TargetNode::new("workerid1");
    RenderOverrides {
        target_node: Some(match hostname {
            Some(hostname) => target.hostname(hostname),
            None => target,
        }),
        ..RenderOverrides::default()
    }
}

fn constraints(input: &RenderInput, settings: &SwarmSettings, overrides: &RenderOverrides) -> Vec<String> {
    let doc = parsed(&render_with(input, settings, overrides).expect("render").yaml);
    doc["services"]["app"]["deploy"]["placement"]["constraints"]
        .as_sequence()
        .map(|list| list.iter().map(|item| item.as_str().unwrap().to_owned()).collect())
        .unwrap_or_default()
}

#[test]
fn a_target_node_replaces_the_manager_pin() {
    let mut input = input();
    input.mounts = vec![volume()];
    input.first_deploy_node = Some("manager-1");
    let rendered = render_with(&input, &SwarmSettings::default(), &targeting(Some("worker-1"))).unwrap();
    assert!(!rendered.yaml.contains("manager"), "{}", rendered.yaml);
    assert_eq!(rendered.warnings.len(), 1);
    assert_golden("targeted_worker", &rendered.yaml);
}

#[test]
fn a_target_node_is_kept_for_stateless_services_and_beside_other_constraints() {
    let none = SwarmSettings::default();
    assert_eq!(constraints(&input(), &none, &targeting(None)), ["node.id == workerid1"]);
    let user = settings(json!({"placement": {"Constraints": [
        "node.labels.zone==a", "node.id==workerid1", "node.hostname==WORKER-1", "node.role==worker"
    ]}}));
    assert_eq!(
        constraints(&input(), &user, &targeting(Some("worker-1"))),
        [
            "node.labels.zone == a",
            "node.id == workerid1",
            "node.hostname == WORKER-1",
            "node.role == worker"
        ]
    );
}

#[test]
fn constraints_contradicting_the_target_node_are_rejected() {
    for constraint in [
        "node.id==other",
        "node.id!=workerid1",
        "node.hostname==manager-1",
        "node.hostname!=worker-1",
    ] {
        let user = settings(json!({"placement": {"Constraints": [constraint]}}));
        let errors = render_with(&input(), &user, &targeting(Some("worker-1"))).unwrap_err();
        assert_eq!(errors[0].field, "placement.Constraints", "{constraint}");
        assert!(errors[0].message.contains("worker-1"), "{}", errors[0].message);
    }
    let bad = RenderOverrides {
        target_node: Some(TargetNode::new("a b")),
        ..RenderOverrides::default()
    };
    let errors = render_with(&input(), &SwarmSettings::default(), &bad).unwrap_err();
    assert_eq!(errors[0].field, "target_node");
}

#[test]
fn data_on_another_node_is_never_left_behind() {
    let mut input = input();
    input.mounts = vec![volume()];
    let pinned = settings(json!({"pinned_node": "manager-1"}));
    let errors = render_with(&input, &pinned, &targeting(Some("worker-1"))).unwrap_err();
    assert_eq!(errors[0].field, "target_node");
    assert!(errors[0].message.contains("manager-1"));
    assert_eq!(
        constraints(&input, &pinned, &targeting(None)),
        ["node.id == workerid1", "node.hostname == manager-1"]
    );
    assert_eq!(
        constraints(&input, &pinned, &targeting(Some("manager-1"))),
        ["node.id == workerid1"]
    );

    let moved =
        settings(json!({"pinned_node": "manager-1", "placement": {"Constraints": ["node.hostname==worker-1"]}}));
    assert_eq!(render(&input, &moved).unwrap_err()[0].field, "placement.Constraints");

    input.mounts.clear();
    assert_eq!(
        constraints(&input, &pinned, &targeting(Some("worker-1"))),
        ["node.id == workerid1"]
    );
}

#[test]
fn a_platform_constraint_keeps_the_data_pin() {
    let mut input = input();
    input.mounts = vec![volume()];
    input.first_deploy_node = Some("node-a");
    let user = settings(json!({"placement": {"Constraints": ["node.platform.os==linux"]}}));
    assert_eq!(
        constraints(&input, &user, &RenderOverrides::default()),
        ["node.platform.os == linux", "node.hostname == node-a"]
    );
}

#[test]
fn platforms_become_node_constraints() {
    let arm = settings(json!({"placement": {"Platforms": [{"Architecture": "arm64", "OS": "linux"}]}}));
    let out = yaml(&input(), &arm);
    assert!(!out.contains("platforms:"), "{out}");
    assert_eq!(
        constraints(&input(), &arm, &RenderOverrides::default()),
        ["node.platform.os == linux", "node.platform.arch == aarch64"]
    );

    let either = settings(json!({"placement": {"Platforms": [
        {"Architecture": "amd64", "OS": "linux"}, {"Architecture": "arm64", "OS": "linux"}
    ]}}));
    assert_eq!(render(&input(), &either).unwrap_err()[0].field, "placement.Platforms");
}

#[test]
fn an_entrypoint_is_rendered_only_when_set() {
    assert!(!yaml(&input(), &SwarmSettings::default()).contains("entrypoint"));
    let overrides = RenderOverrides {
        entrypoint: vec!["/bin/$SHELL".into()],
        ..RenderOverrides::default()
    };
    let doc = parsed(
        &render_with(&input(), &SwarmSettings::default(), &overrides)
            .unwrap()
            .yaml,
    );
    assert_eq!(doc["services"]["app"]["entrypoint"][0], "/bin/$$SHELL");
}

#[laravel::test]
async fn a_libsql_swarm_plan_carries_its_shell_entrypoint(_app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Owner",
        email: "libsql@example.com",
        password: "password123",
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        name: "edge",
        slug: "edge",
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: "edge-db",
        kind: ServiceKind::Database,
        db_kind: Some("libsql"),
        port: 8080,
    })
    .await?;
    update!(service {
        deploy_mode: DeployMode::Swarm,
    })
    .await?;
    let service = Service::find_or_fail(service.id).await?;

    let mut plan = plan_deploy(&service, "", 1).unwrap();
    apply_options(&mut plan, &service, &[], &[]).unwrap();
    let container = plan.container().unwrap();
    let swarm = plan.swarm().unwrap();
    assert_eq!(swarm.overrides().entrypoint, ["/bin/sh"]);

    let mut input = input();
    input.command = container.command.clone();
    let rendered = render_with(&input, &swarm.settings, &swarm.overrides()).unwrap();
    let doc = parsed(&rendered.yaml);
    assert_eq!(doc["services"]["app"]["entrypoint"][0], "/bin/sh");
    assert_eq!(doc["services"]["app"]["command"][0], "-c");
    Ok(())
}
