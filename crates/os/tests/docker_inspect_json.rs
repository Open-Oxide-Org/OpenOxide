//! The wire behaviour of the inspect types: field names, and what a `null` or absent field decodes to.

use oxos::docker::core::types::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fmt::Debug;

/// Every field may be absent; `strict` lists the only ones that also refuse an explicit `null`.
fn check<T: Serialize + DeserializeOwned + Default + PartialEq + Debug>(keys: &[&str], strict: &[&str]) {
    let empty = serde_json::to_value(T::default()).unwrap();
    let mut actual: Vec<&str> = empty.as_object().unwrap().keys().map(String::as_str).collect();
    let mut expected = keys.to_vec();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected, "{}", std::any::type_name::<T>());
    assert_eq!(serde_json::from_value::<T>(json!({})).unwrap(), T::default());

    for key in keys {
        let mut one = serde_json::Map::new();
        one.insert((*key).into(), Value::Null);
        let decoded = serde_json::from_value::<T>(Value::Object(one));
        if strict.contains(key) {
            assert!(decoded.is_err(), "{key} of {}", std::any::type_name::<T>());
        } else {
            assert_eq!(decoded.unwrap(), T::default(), "{key}");
        }
    }
}

fn words(keys: &str) -> Vec<&str> {
    keys.split_whitespace().collect()
}

macro_rules! check {
    ($ty:ty, $keys:literal) => {
        check::<$ty>(&words($keys), &[])
    };
}

#[test]
fn inspect_types_keep_their_field_names_and_null_handling() {
    check!(ObjectVersion, "Index");
    check!(
        ContainerInspect,
        "Id Created Path Args State Image Name RestartCount Driver Platform MountLabel ProcessLabel ExecIDs HostConfig Config NetworkSettings Mounts"
    );
    check!(
        ContainerInspectState,
        "Status Running Paused Restarting OOMKilled Dead Pid ExitCode Error StartedAt FinishedAt Health"
    );
    check!(ContainerHealthInspect, "Status FailingStreak");
    check!(
        ContainerInspectConfig,
        "Hostname Domainname User Env Cmd Image WorkingDir Entrypoint Labels"
    );
    check!(
        ContainerInspectNetworkSettings,
        "IPAddress IPPrefixLen Gateway MacAddress Ports Networks"
    );
    check!(ContainerInspectPortBinding, "HostIp HostPort");
    check!(
        ContainerInspectMount,
        "Type Name Source Destination Driver Mode RW Propagation"
    );
    check!(
        ServiceInspect,
        "ID Version CreatedAt UpdatedAt Spec Endpoint UpdateStatus"
    );
    check!(ServiceUpdateStatus, "State Message StartedAt CompletedAt");
    check!(ServiceSpec, "Name Labels Mode TaskTemplate");
    check!(ServiceEndpoint, "Spec Ports");
    check!(
        NetworkInspect,
        "Id Name Created Scope Driver EnableIPv6 Internal Attachable Ingress IPAM Containers Options Labels"
    );
    check!(
        VolumeInspect,
        "Name Driver Mountpoint CreatedAt Status Labels Scope Options"
    );
    check!(
        ImageInspect,
        "Id RepoTags RepoDigests Created Size VirtualSize Architecture Os Config"
    );
    check!(
        NodeInspect,
        "ID Version CreatedAt UpdatedAt Spec Description Status ManagerStatus"
    );
    check!(NodeDescription, "Hostname Engine Resources");
    check!(ResourceQuantity, "NanoCPUs MemoryBytes");
    check!(NodeEngine, "EngineVersion");
    check::<NodeManagerStatus>(&words("Leader Reachability Addr"), &["Leader"]);
    check!(NodeSpec, "Name Labels Role Availability");
    check!(NodeStatus, "State Addr");
    check!(TaskInspect, "ID NodeID Spec Status");
    check!(TaskSpec, "Resources");
    check!(TaskResources, "Reservations");
    check!(TaskStatus, "State");
    check!(SecretInspect, "ID Version CreatedAt UpdatedAt Spec");
    check!(SecretSpec, "Name Labels");
    check!(ConfigInspect, "ID Version CreatedAt UpdatedAt Spec");
}
