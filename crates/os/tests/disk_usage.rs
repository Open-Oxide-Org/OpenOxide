use std::fs;

use oxos::OsCli;
use oxos::disk::usage::{Inodes, UsageError, UsageKind, parse_folder, parse_mounts};
use oxos::exec::{CommandExecutor, LocalExecutor};
use tokio_util::sync::CancellationToken;

fn local() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

#[test]
fn mounts_join_space_with_inodes_and_skip_virtual_filesystems() {
    let mounts = parse_mounts(
        "S\n\
         Filesystem Type 1024-blocks Used Available Capacity Mounted on\n\
         /dev/vda1 ext4 1000 900 50 95% /\n\
         tmpfs tmpfs 500 0 500 0% /run\n\
         overlay overlay 1000 900 50 95% /var/lib/docker/overlay2/x/merged\n\
         /dev/vdb btrfs 2000 100 1900 5% /mnt/my data\n\
         I\n\
         Filesystem Inodes IUsed IFree IUse% Mounted on\n\
         /dev/vda1 100 90 10 90% /\n\
         /dev/vdb 0 0 0 - /mnt/my data\n",
    );

    assert_eq!(
        mounts.iter().map(|mount| mount.path.as_str()).collect::<Vec<_>>(),
        ["/", "/mnt/my data"]
    );
    assert_eq!(mounts[0].size, 1000 * 1024);
    assert_eq!(mounts[0].available, 50 * 1024);
    assert_eq!(mounts[0].inodes, Some(Inodes { total: 100, used: 90 }));
    assert_eq!(mounts[1].inodes, None);
}

#[test]
fn a_scan_that_ran_out_of_time_has_no_total() {
    let folder = parse_folder("P\t/var\nE\td\t8\t./log\nE\tf\t4\t./a b\n", 1).unwrap();

    assert_eq!(folder.total, None);
    assert!(folder.truncated);
    assert_eq!(folder.entries.len(), 1);
    assert_eq!(folder.entries[0].name, "log");
    assert!(parse_folder("", 1).is_none());
}

#[tokio::test]
async fn folders_and_files_are_listed_largest_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    // A name a shell would act on, to show paths are only ever arguments.
    let target = root.join("it's $(touch pwned)");
    fs::create_dir_all(target.join("deep/deeper")).unwrap();
    fs::write(target.join("deep/deeper/blob"), vec![1u8; 512 * 1024]).unwrap();
    fs::write(target.join("medium"), vec![1u8; 128 * 1024]).unwrap();
    fs::write(target.join("small"), b"x").unwrap();
    std::os::unix::fs::symlink("deep", target.join("link")).unwrap();

    let executor = local();
    let folder = OsCli::new(&executor)
        .disk()
        .folder_usage(target.to_str().unwrap())
        .run_cancelled(&CancellationToken::new())
        .await
        .unwrap();

    let names: Vec<_> = folder.entries.iter().map(|entry| entry.name.as_str()).collect();
    assert_eq!(&names[..2], ["deep", "medium"]);
    assert_eq!(folder.entries[0].kind, UsageKind::Directory);
    assert_eq!(folder.entries[1].kind, UsageKind::File);
    let link = folder.entries.iter().find(|entry| entry.name == "link").unwrap();
    assert_eq!(link.kind, UsageKind::Symlink);
    assert!(folder.total.unwrap() >= 640 * 1024);
    assert!(!folder.truncated);
    assert!(!root.join("pwned").exists() && !target.join("pwned").exists());

    let capped = OsCli::new(&executor)
        .disk()
        .folder_usage(target.to_str().unwrap())
        .limit(1)
        .run_cancelled(&CancellationToken::new())
        .await
        .unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.entries[0].name, "deep");
}

#[tokio::test]
async fn a_missing_folder_is_refused_and_a_cancelled_scan_says_so() {
    let executor = local();
    let os = OsCli::new(&executor);

    let missing = os
        .disk()
        .folder_usage("/no/such/folder")
        .run_cancelled(&CancellationToken::new())
        .await;
    assert!(matches!(missing, Err(UsageError::NotAFolder)), "{missing:?}");

    let cancel = CancellationToken::new();
    cancel.cancel();
    let cancelled = os.disk().folder_usage("/usr").run_cancelled(&cancel).await;
    assert!(matches!(cancelled, Err(UsageError::Cancelled)), "{cancelled:?}");
}

#[tokio::test]
async fn this_machines_root_filesystem_is_reported() {
    let executor = local();
    let mounts = OsCli::new(&executor).disk().mount_usage().run().await.unwrap();

    let root = mounts.iter().find(|mount| mount.path == "/").unwrap();
    assert!(root.size >= root.used && root.used > 0);
}
