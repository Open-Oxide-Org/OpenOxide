use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use oxos::OsCli;
use oxos::dir::{EntryKind, PinnedError, PinnedFailure, parse_listing};
use oxos::exec::{CommandExecutor, LocalExecutor};
use sha2::{Digest, Sha256};

fn local() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

fn scratch() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().to_str().unwrap().to_owned();
    (dir, path)
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn refused<T: std::fmt::Debug>(result: Result<T, PinnedError>) -> PinnedFailure {
    match result {
        Err(PinnedError::Refused(failure)) => failure,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

const AWKWARD: [&str; 6] = ["with space", "quo'te\"d", "$(id)", "-rf", "new\nline", "$HOME"];

#[tokio::test]
async fn lists_every_kind_and_awkward_names() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();
    for name in AWKWARD {
        std::fs::write(Path::new(&root).join(name), "x").unwrap();
    }
    std::fs::create_dir(Path::new(&root).join("sub")).unwrap();
    symlink("sub", Path::new(&root).join("to-sub")).unwrap();
    symlink("nowhere", Path::new(&root).join("broken")).unwrap();

    let listing = pinned.list(100).await.unwrap();
    assert!(!listing.truncated);
    assert_eq!(listing.entries.len(), AWKWARD.len() + 3);
    let find = |name: &str| listing.entries.iter().find(|entry| entry.name == name).unwrap();
    for name in AWKWARD {
        assert_eq!(find(name).kind, EntryKind::File);
        assert_eq!(find(name).size, 1);
    }
    assert_eq!(find("sub").kind, EntryKind::Directory);
    assert_eq!(find("to-sub").target_kind, Some(EntryKind::Directory));
    assert_eq!(find("to-sub").link_target.as_deref(), Some("sub"));
    assert_eq!(find("broken").target_kind, None);

    let capped = pinned.list(2).await.unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.entries.len(), 2);
}

#[test]
fn a_cut_off_listing_is_not_trusted() {
    assert!(parse_listing(b"f\0f\0", 10).is_none());
    assert_eq!(parse_listing(b"", 10).unwrap().entries.len(), 0);
}

#[tokio::test]
async fn reads_bytes_and_caps_them() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();
    let content = b"line\r\n\0binary\xff\n";
    std::fs::write(Path::new(&root).join("f"), content).unwrap();

    let read = pinned.read("f", 1024).await.unwrap();
    assert_eq!(read.bytes, content);
    assert_eq!(read.size, content.len() as u64);
    assert_eq!(pinned.read("f", 4).await.unwrap().bytes, b"line");
    assert_eq!(refused(pinned.read_whole("f", 4).await), PinnedFailure::TooLarge);
}

#[tokio::test]
async fn symlinks_never_redirect_an_operation() {
    let (_guard, root) = scratch();
    let executor = local();
    let os = OsCli::new(&executor);
    let real = Path::new(&root).join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("secret"), "keep").unwrap();
    symlink(&real, Path::new(&root).join("alias")).unwrap();
    symlink("real/secret", Path::new(&root).join("link")).unwrap();

    let through_alias = os.dir(format!("{root}/alias")).pinned();
    assert_eq!(refused(through_alias.list(10).await), PinnedFailure::NotCanonical);
    assert_eq!(
        refused(through_alias.remove("secret").await),
        PinnedFailure::NotCanonical
    );

    let pinned = os.dir(&root).pinned();
    assert_eq!(refused(pinned.read("link", 10).await), PinnedFailure::NotAFile);
    assert_eq!(
        refused(pinned.replace("link", &sha(b"keep"), b"new").await),
        PinnedFailure::NotAFile
    );
    assert_eq!(
        pinned.resolve("link").await.unwrap().path,
        format!("{root}/real/secret")
    );
    assert_eq!(pinned.resolve("alias").await.unwrap().kind, EntryKind::Directory);

    pinned.remove("alias").await.unwrap();
    assert_eq!(std::fs::read_to_string(real.join("secret")).unwrap(), "keep");
}

#[tokio::test]
async fn replace_keeps_the_mode_and_refuses_stale_or_short_writes() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();
    let file = Path::new(&root).join("$(id)");
    std::fs::write(&file, "old\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();

    assert_eq!(
        refused(pinned.replace("$(id)", &sha(b"other"), b"new\n").await),
        PinnedFailure::Changed
    );
    pinned.replace("$(id)", &sha(b"old\n"), b"new\r\n").await.unwrap();

    assert_eq!(std::fs::read(&file).unwrap(), b"new\r\n");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o640);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "no temp file is left");

    pinned.replace("$(id)", &sha(b"new\r\n"), b"").await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"");
}

#[tokio::test]
async fn create_and_rename_never_overwrite() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();

    pinned.create_file("a").await.unwrap();
    pinned.create_dir("d").await.unwrap();
    assert_eq!(refused(pinned.create_file("a").await), PinnedFailure::Exists);
    assert_eq!(refused(pinned.create_dir("a").await), PinnedFailure::Exists);
    symlink("nowhere", Path::new(&root).join("dangling")).unwrap();
    assert_eq!(refused(pinned.create_file("dangling").await), PinnedFailure::Exists);

    assert_eq!(refused(pinned.rename("a", "d").await), PinnedFailure::Exists);
    assert_eq!(refused(pinned.rename("gone", "b").await), PinnedFailure::Missing);
    pinned.rename("a", "-b c").await.unwrap();
    assert!(Path::new(&root).join("-b c").is_file());
}

#[tokio::test]
async fn remove_takes_a_tree_and_reports_what_is_missing() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();
    std::fs::create_dir_all(Path::new(&root).join("tree/deep")).unwrap();
    std::fs::write(Path::new(&root).join("tree/deep/f"), "x").unwrap();

    pinned.remove("tree").await.unwrap();
    assert!(!Path::new(&root).join("tree").exists());
    assert_eq!(refused(pinned.remove("tree").await), PinnedFailure::Missing);
}

#[tokio::test]
async fn an_upload_is_staged_verified_and_moved_into_place() {
    let (_guard, root) = scratch();
    let executor = local();
    let pinned = OsCli::new(&executor).dir(&root).pinned();
    let content = [b"abc\0".as_slice(), b"\xffdef"].concat();

    let staged = pinned.stage("blob").await.unwrap();
    pinned.append(&staged, &content[..4]).await.unwrap();
    assert_eq!(
        refused(
            pinned
                .commit(&staged, "blob", content.len() as u64, &sha(&content))
                .await
        ),
        PinnedFailure::Incomplete
    );
    pinned.append(&staged, &content[4..]).await.unwrap();
    pinned
        .commit(&staged, "blob", content.len() as u64, &sha(&content))
        .await
        .unwrap();

    assert_eq!(std::fs::read(Path::new(&root).join("blob")).unwrap(), content);
    assert_eq!(refused(pinned.stage("blob").await), PinnedFailure::Exists);
    let second = pinned.stage("other").await.unwrap();
    pinned.discard(&second).await.unwrap();
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
}
