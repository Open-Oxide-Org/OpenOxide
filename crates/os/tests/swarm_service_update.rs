use oxos::docker::DockerCli;
use oxos::docker::core::Protocol;
use oxos::docker::handles::services::{
    MountTarget, PayloadMount, PayloadName, PublishMode, PublishedPort, ServiceMount, ServiceUpdateBuilder,
    SpreadPreference,
};

fn target(path: &str) -> MountTarget {
    MountTarget::new(path).unwrap()
}

fn name(value: &str) -> PayloadName {
    PayloadName::new(value).unwrap()
}

/// The flags between `service update` and the service name.
fn flags(edit: impl FnOnce(ServiceUpdateBuilder<'_>) -> ServiceUpdateBuilder<'_>) -> Vec<String> {
    let cli = DockerCli::new_local();
    let argv = edit(cli.services().update("svc_app")).argv();
    assert_eq!(argv[..2], ["service", "update"]);
    assert_eq!(argv.last().unwrap(), "svc_app");
    argv[2..argv.len() - 1].to_vec()
}

#[test]
fn ports_are_added_with_every_field_and_removed_by_target() {
    let args = flags(|update| {
        update
            .publish_add(PublishedPort::new(8080, 80).unwrap())
            .publish_add(
                PublishedPort::new(53, 5353)
                    .unwrap()
                    .protocol(Protocol::Udp)
                    .mode(PublishMode::Host),
            )
            .publish_rm(443, Protocol::Tcp)
    });
    assert_eq!(
        args,
        [
            "--publish-add",
            "published=8080,target=80,protocol=tcp,mode=ingress",
            "--publish-add",
            "published=53,target=5353,protocol=udp,mode=host",
            "--publish-rm",
            "443/tcp",
        ]
    );
}

#[test]
fn mounts_cover_volume_bind_and_tmpfs() {
    let args = flags(|update| {
        update
            .mount_add(ServiceMount::volume("pg-data", target("/var/lib/data")).unwrap())
            .mount_add(
                ServiceMount::bind("/etc/app dir", target("/etc/app"))
                    .unwrap()
                    .read_only(),
            )
            .mount_add(ServiceMount::tmpfs(target("/tmp")))
            .mount_rm(&target("/old"))
    });
    assert_eq!(
        args,
        [
            "--mount-add",
            "type=volume,source=pg-data,target=/var/lib/data",
            "--mount-add",
            "type=bind,source=/etc/app dir,target=/etc/app,readonly",
            "--mount-add",
            "type=tmpfs,target=/tmp",
            "--mount-rm",
            "/old",
        ]
    );
}

#[test]
fn configs_and_secrets_carry_target_owner_and_mode() {
    let args = flags(|update| {
        update
            .config_add(PayloadMount::new(name("app_conf_v2")).target("/etc/app.yml").unwrap())
            .config_rm(&name("app_conf_v1"))
            .secret_add(
                PayloadMount::new(name("db_password_v2"))
                    .target("db_password")
                    .unwrap()
                    .owner(1000, 1001)
                    .mode(0o400),
            )
            .secret_rm(&name("db_password_v1"))
    });
    assert_eq!(
        args,
        [
            "--config-add",
            "source=app_conf_v2,target=/etc/app.yml",
            "--config-rm",
            "app_conf_v1",
            "--secret-add",
            "source=db_password_v2,target=db_password,uid=1000,gid=1001,mode=0400",
            "--secret-rm",
            "db_password_v1",
        ]
    );
}

#[test]
fn placement_preferences_spread_over_node_or_engine_labels() {
    let zone = SpreadPreference::node_label("zone").unwrap();
    let rack = SpreadPreference::engine_label("rack").unwrap();
    let args = flags(|update| update.placement_pref_add(&zone).placement_pref_rm(&rack));
    assert_eq!(
        args,
        [
            "--placement-pref-add",
            "spread=node.labels.zone",
            "--placement-pref-rm",
            "spread=engine.labels.rack",
        ]
    );
}

#[test]
fn values_that_could_add_fields_or_flags_are_refused() {
    assert_eq!(PublishedPort::new(0, 80), None);
    assert_eq!(PublishedPort::new(80, 0), None);
    assert_eq!(MountTarget::new("relative"), None);
    assert_eq!(MountTarget::new("/data,readonly"), None);
    assert_eq!(MountTarget::new("/data\"x"), None);
    assert_eq!(MountTarget::new("/data\nx"), None);
    assert_eq!(ServiceMount::volume("a,type=bind", target("/data")), None);
    assert_eq!(ServiceMount::bind("/src,target=/etc", target("/data")), None);
    assert_eq!(ServiceMount::bind("src", target("/data")), None);
    assert_eq!(PayloadName::new("--force"), None);
    assert_eq!(PayloadName::new("a,target=/etc/passwd"), None);
    assert_eq!(PayloadMount::new(name("conf")).target("x,uid=0"), None);
    assert_eq!(PayloadMount::new(name("conf")).target("../x"), None);
    assert_eq!(SpreadPreference::node_label("zone,spread=x"), None);
}
