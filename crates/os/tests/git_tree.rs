use std::path::Path;
use std::process::Command;

use oxos::OsCli;
use oxos::exec::{CommandExecutor, ExecError, LocalExecutor};
use oxos::git::handles::{is_object_id, parse_ls_tree};

const A: &str = "1111111111111111111111111111111111111111";
const B: &str = "2222222222222222222222222222222222222222";

fn local() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

#[test]
fn renders_the_tree_and_blob_commands_without_filters() -> Result<(), ExecError> {
    let executor = local();
    let git = OsCli::new(&executor).git().with_repository("/srv/repo");

    assert_eq!(
        git.ls_tree().print(),
        "git -c safe.directory=/srv/repo -C /srv/repo ls-tree -r -l -z HEAD"
    );
    assert_eq!(
        git.ls_tree().path("config/app.yml").print(),
        "git -c safe.directory=/srv/repo -C /srv/repo ls-tree -r -l -z HEAD -- config/app.yml"
    );
    assert_eq!(
        git.cat_file(A).print()?,
        format!("git -c safe.directory=/srv/repo -C /srv/repo cat-file blob {A}")
    );
    Ok(())
}

#[test]
fn keeps_odd_names_and_skips_links_and_submodules() {
    let output = format!(
        "100644 blob {A}      12\ta file.txt\0\
         100755 blob {B}       0\tbin/two\nlines\tand tab\0\
         120000 blob {A}       4\tlink\0\
         160000 commit {B}       -\tvendor/lib\0"
    );

    let listing = parse_ls_tree(&output, 10);

    let paths: Vec<&str> = listing.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, ["a file.txt", "bin/two\nlines\tand tab"]);
    assert_eq!(listing.entries[0].mode, "100644");
    assert_eq!(listing.entries[0].blob, A);
    assert_eq!(listing.entries[0].size, 12);
    assert!(!listing.truncated);
}

#[test]
fn caps_the_listing_and_says_so() {
    let output: String = (0..4).map(|n| format!("100644 blob {A} 1\tf{n}\0")).collect();

    let cut = parse_ls_tree(&output, 3);
    assert_eq!(cut.entries.len(), 3);
    assert!(cut.truncated);
    assert!(!parse_ls_tree(&output, 4).truncated);
    // Links past the cap are not files that were left out.
    let link = format!("100644 blob {A} 1\ta\x00120000 blob {A} 1\tb\0");
    assert!(!parse_ls_tree(&link, 1).truncated);
}

#[tokio::test]
async fn refuses_anything_but_an_object_id() {
    let executor = local();
    let git = OsCli::new(&executor).git();

    for blob in [
        "",
        "HEAD",
        "HEAD:secret",
        "--filters",
        "1234567",
        &"g".repeat(40),
        &format!("{A} "),
    ] {
        assert!(!is_object_id(blob), "{blob:?}");
        assert!(
            matches!(git.cat_file(blob).run().await, Err(ExecError::InvalidData(_))),
            "{blob:?}"
        );
    }
    assert!(is_object_id(&"a".repeat(64)));
}

fn git_in(dir: &Path, args: &[&str]) -> std::io::Result<()> {
    let status = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-C"])
        .arg(dir)
        .args(args)
        .status()?;
    assert!(status.success(), "git {args:?}");
    Ok(())
}

#[tokio::test]
async fn lists_and_reads_the_committed_files() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("oxos-tree-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("conf dir"))?;
    std::fs::write(dir.join("conf dir/app file.yml"), "a: 1\n")?;
    std::os::unix::fs::symlink("/etc/passwd", dir.join("link"))?;
    git_in(&dir, &["init", "-q"])?;
    git_in(&dir, &["add", "-A"])?;
    git_in(&dir, &["commit", "-q", "-m", "one"])?;
    // The working tree may already hold a patch; reads come from the commit.
    std::fs::write(dir.join("conf dir/app file.yml"), "patched\n")?;

    let executor = local();
    let git = OsCli::new(&executor)
        .git()
        .with_repository(dir.to_string_lossy().into_owned());
    let listing = git.ls_tree().run().await?;

    assert_eq!(listing.entries.len(), 1);
    assert_eq!(listing.entries[0].path, "conf dir/app file.yml");
    assert_eq!(listing.entries[0].size, 5);
    assert_eq!(git.cat_file(listing.entries[0].blob.as_str()).run().await?, "a: 1\n");
    assert!(git.ls_tree().path("link").run().await?.entries.is_empty());
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
