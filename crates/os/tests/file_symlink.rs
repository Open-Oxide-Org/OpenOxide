use oxos::OsCli;
use oxos::exec::script::IntoCommand;
use oxos::exec::{CommandExecutor, ExecError, LocalExecutor};

fn local() -> CommandExecutor {
    CommandExecutor::Local(LocalExecutor::new())
}

#[test]
fn renders_a_quoted_symlink_test() {
    let executor = local();
    let os = OsCli::new(&executor);

    assert_eq!(
        os.file("/srv/repo/config").is_symlink().build_str(),
        "test -L '/srv/repo/config'"
    );
    assert_eq!(os.file("/srv/a b").is_symlink().build_str(), "test -L '/srv/a b'");
}

#[tokio::test]
async fn succeeds_only_for_a_link_itself() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("oxos-symlink-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("file");
    let link = dir.join("link");
    let dangling = dir.join("dangling");
    std::fs::write(&file, "x")?;
    std::os::unix::fs::symlink(&file, &link)?;
    std::os::unix::fs::symlink(dir.join("missing"), &dangling)?;
    let executor = local();
    let os = OsCli::new(&executor);
    let is_link = async |path: &std::path::Path| {
        let path = path.to_string_lossy().into_owned();
        match os.file(path.as_str()).is_symlink().run().await {
            Ok(_) => Ok(true),
            Err(ExecError::CommandFailed { code: Some(1), .. }) => Ok(false),
            Err(error) => Err(error),
        }
    };

    assert!(is_link(&link).await?);
    assert!(is_link(&dangling).await?, "a dangling link is still a link");
    assert!(!is_link(&file).await?);
    assert!(!is_link(&dir.join("missing")).await?);
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}

/// What a patch write runs over SSH: no mode and no rename, so an existing file keeps its mode.
#[test]
fn a_plain_stdin_write_fills_the_file_in_place() {
    let executor = local();
    let os = OsCli::new(&executor);

    assert_eq!(
        os.file("/srv/repo/run.sh").write_stdin().build_str(),
        "tee '/srv/repo/run.sh' > /dev/null"
    );
}
