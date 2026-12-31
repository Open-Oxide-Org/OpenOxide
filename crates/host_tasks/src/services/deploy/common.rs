use os::OsCli;
use os::docker::DockerCli;
use os::docker::error::is_already_exists;
use os::exec::ExecError;
use os::file::FileMode;
use serde_json::Value;
use std::time::Duration;

pub async fn ensure_dir(cli: &OsCli<'_>, dir: &str) -> Result<(), String> {
    let out = cli
        .dir_api()
        .dir(dir)
        .create()
        .with_parents()
        .run()
        .await
        .map_err(|e| format!("mkdir failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("mkdir failed: {}", out.stderr));
    }
    Ok(())
}

pub async fn ensure_network(docker: &DockerCli, network: &str) -> Result<(), String> {
    let networks = docker.networks();
    match networks.inspect_cmd(network).run().await {
        Ok(_) => Ok(()),
        Err(ExecError::CommandFailed { .. }) => match networks.create(network).run().await {
            Ok(_) => Ok(()),
            // A concurrent deployment created it between the inspect and the create.
            Err(error) if is_already_exists(&error) => Ok(()),
            Err(error) => Err(error.to_string()),
        },
        Err(error) => Err(error.to_string()),
    }
}

pub(crate) async fn write_file(cli: &OsCli<'_>, path: &str, content: &str) -> Result<(), String> {
    let out = cli
        .file_api()
        .file(path)
        .write(content)
        .execute()
        .await
        .map_err(|e| format!("write {path} failed: {e}"))?;
    if !out.status.success() {
        return Err(format!("write {path} failed: {}", out.stderr));
    }
    Ok(())
}

/// The variables hold secrets: owner-only, and never readable half written.
pub(crate) async fn write_env_file(cli: &OsCli<'_>, path: &str, content: &str) -> Result<(), String> {
    cli.file_api()
        .file(path)
        .write_stdin()
        .mode(FileMode::OwnerReadWrite)
        .atomic()
        .execute(content)
        .await
        .map_err(|e| format!("write {path} failed: {e}"))
}

pub(crate) async fn write_stack_file(cli: &OsCli<'_>, path: &str, yaml: &str) -> Result<(), String> {
    if let Some((dir, _)) = path.rsplit_once('/') {
        ensure_dir(cli, dir).await?;
    }
    cli.file_api()
        .file(path)
        .write_stdin()
        .mode(FileMode::OwnerReadWrite)
        .execute(yaml.to_owned())
        .await
        .map_err(|e| format!("writing the stack file failed: {e}"))?;
    Ok(())
}

/// What a container without a slow healthcheck is given.
pub(crate) const DEFAULT_LIMIT: Duration = Duration::from_secs(180);

/// Docker's own values for healthcheck settings left unset.
pub(crate) const INTERVAL: u64 = 30;

pub(crate) const TIMEOUT: u64 = 30;

pub(crate) const RETRIES: u64 = 3;

/// Long enough for the start period and every retry to run, at least three minutes and at most
/// `cap`. `healthcheck` is the JSON Docker reports, in nanoseconds.
pub fn ready_limit(healthcheck: &str, cap: Duration) -> Duration {
    let Ok(check) = serde_json::from_str::<Value>(healthcheck) else {
        return DEFAULT_LIMIT;
    };
    let seconds = |key: &str, unset: u64| {
        check[key]
            .as_u64()
            .filter(|nanos| *nanos > 0)
            .map_or(unset, |nanos| nanos.div_ceil(1_000_000_000))
    };
    let retries = check["Retries"].as_u64().filter(|n| *n > 0).unwrap_or(RETRIES);
    let attempt = seconds("Interval", INTERVAL).saturating_add(seconds("Timeout", TIMEOUT));
    let needed = seconds("StartPeriod", 0).saturating_add(attempt.saturating_mul(retries.saturating_add(1)));
    Duration::from_secs(needed)
        .max(DEFAULT_LIMIT)
        .min(cap.max(DEFAULT_LIMIT))
}
