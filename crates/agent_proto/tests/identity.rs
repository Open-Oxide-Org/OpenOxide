use std::fs;
use std::os::unix::fs::PermissionsExt;

use agent_proto::identity::{IdentityError, load_or_create};

#[test]
fn the_key_is_private_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("agent-identity/panel.key");

    let created = load_or_create(&path).unwrap();
    let loaded = load_or_create(&path).unwrap();

    assert_eq!(created.public(), loaded.public());
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_damaged_key_is_reported_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.key");
    fs::write(&path, b"short").unwrap();

    assert!(matches!(load_or_create(&path), Err(IdentityError::Corrupt(_))));
    assert_eq!(fs::read(&path).unwrap(), b"short");
}
