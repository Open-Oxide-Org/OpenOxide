//! Application services: built from source, or run from a prebuilt image.

use builder::{Build, BuildStrategy};

use super::container::{check_image, command_words, port_number, web_container};
use super::source::{app_dir, drop_source, source_dir, validate_repository};
use super::{DeployPlan, container_name, drop_source_dir, non_blank};
use crate::models::Service;
use crate::services::deploy::patches::PatchSet;
use crate::services::deploy::secrets::parse_env_pairs;

/// An application that runs a prebuilt image instead of building its repository.
pub(super) fn uses_image(service: &Service) -> bool {
    match service.source_type.as_deref() {
        Some("DOCKER") => true,
        Some(_) => false,
        None => non_blank(&service.repo_url).is_none() && non_blank(&service.image).is_some(),
    }
}

/// A service without a build type builds its Dockerfile.
fn build_strategy(service: &Service) -> Result<(&'static str, BuildStrategy), String> {
    let owned = |value: &Option<String>| non_blank(value).map(str::to_string);
    let kind = non_blank(&service.build_type).unwrap_or("DOCKERFILE");

    Ok(match kind.to_ascii_uppercase().as_str() {
        "DOCKERFILE" => (
            "Dockerfile",
            BuildStrategy::Dockerfile {
                dockerfile: owned(&service.dockerfile_path).unwrap_or_default(),
                context: owned(&service.docker_context_path).unwrap_or_default(),
                target: owned(&service.docker_build_stage),
            },
        ),
        "NIXPACKS" => ("Nixpacks", BuildStrategy::Nixpacks),
        "RAILPACK" => (
            "Railpack",
            BuildStrategy::Railpack {
                version: owned(&service.railpack_version),
            },
        ),
        "HEROKU" => (
            "Heroku",
            BuildStrategy::Heroku {
                version: owned(&service.heroku_version),
            },
        ),
        "PAKETO" => ("Paketo", BuildStrategy::Paketo),
        "STATIC" => (
            "Static",
            BuildStrategy::Static {
                publish_directory: owned(&service.publish_directory).unwrap_or_default(),
                spa: service.is_static_spa,
            },
        ),
        _ => return Err(format!("Unsupported build type: {kind}")),
    })
}

pub(super) fn plan(service: &Service, env_text: &str, deployment_id: u64) -> Result<DeployPlan, String> {
    let id = service.id;
    let name = container_name(id);
    let port = port_number(service.port)?;
    let drop = drop_source(service)?;
    let (repo_url, branch) = match drop {
        Some(_) => (String::new(), String::new()),
        None => {
            let repo_url = service.repo_url.clone().unwrap_or_default();
            let branch = service.branch.clone();
            validate_repository(&repo_url, &branch)?;
            (repo_url, branch)
        }
    };
    let dir = app_dir(id);
    let image = format!("{name}:{deployment_id}");
    let env = parse_env_pairs(env_text);
    let (builder, strategy) = build_strategy(service)?;
    // Dockerfile and static builds never see the runtime environment; buildpacks need it.
    let variables = match strategy {
        BuildStrategy::Dockerfile { .. } | BuildStrategy::Static { .. } => Vec::new(),
        _ => env.clone().into_iter().collect(),
    };
    // The static image is nginx, which always listens on 80.
    let container_port = match strategy {
        BuildStrategy::Static { .. } => 80,
        _ => port,
    };
    let install_command = non_blank(&service.install_command);
    let build_command = non_blank(&service.build_command);
    let start_command = non_blank(&service.start_command);
    let mut notes = Vec::new();
    if install_command.is_some() && !strategy.takes_install_command() {
        notes.push(format!("The custom install command is not used by {builder} builds."));
    }
    if build_command.is_some() && !strategy.takes_commands() {
        notes.push(format!("The custom build command is not used by {builder} builds."));
    }
    // Nixpacks and Railpack bake the start command into the image; the others override it at run.
    let arguments = match non_blank(&service.command_args) {
        Some(arguments) => command_words(arguments)?,
        None => Vec::new(),
    };
    let (entrypoint, mut command) = match (&strategy, start_command) {
        (BuildStrategy::Dockerfile { .. }, Some(start)) => (None, command_words(start)?),
        // Buildpack images only set up their environment through the launcher.
        (BuildStrategy::Heroku { .. } | BuildStrategy::Paketo, Some(start)) => {
            let mut command = vec!["--".to_string()];
            command.extend(command_words(start)?);
            (Some("launcher"), command)
        }
        (BuildStrategy::Static { .. }, Some(_)) => {
            notes.push("The custom start command is not used by Static builds.".to_string());
            (None, Vec::new())
        }
        _ => (None, Vec::new()),
    };
    // Buildpack launchers need their `--` even when only arguments are given.
    if command.is_empty()
        && !arguments.is_empty()
        && matches!(strategy, BuildStrategy::Heroku { .. } | BuildStrategy::Paketo)
    {
        notes.push(format!("Command arguments need a start command with {builder} builds."));
    } else {
        command.extend(arguments);
    }
    let source_dir = match &drop {
        Some(_) => drop_source_dir(service, &dir)?,
        None => source_dir(&dir, service.build_path.as_deref())?,
    };
    let build = Build {
        install_command: install_command.map(str::to_string),
        build_command: build_command.map(str::to_string),
        start_command: start_command.map(str::to_string),
        source_dir: source_dir.clone(),
        image: image.clone(),
        strategy,
        variables,
    };
    // Planned again where it is built; this refuses a bad path before anything is touched.
    build.plan().map_err(|error| error.to_string())?;

    Ok(DeployPlan::App {
        patches: PatchSet::default(),
        submodules: service.enable_submodules && drop.is_none(),
        drop,
        source_dir,
        build,
        builder,
        notes,
        container: web_container(service, image, env, container_port, entrypoint, command)?,
        dir,
        repo_url,
        branch,
    })
}

/// An application that runs a prebuilt image.
pub(super) fn image_plan(service: &Service, env_text: &str) -> Result<DeployPlan, String> {
    let image = non_blank(&service.image).ok_or("Service has no Docker image.")?;
    check_image(image)?;
    let port = port_number(service.port)?;
    let start = non_blank(&service.start_command);
    let mut command = start.map(command_words).transpose()?.unwrap_or_default();
    if let Some(arguments) = non_blank(&service.command_args) {
        command.extend(command_words(arguments)?);
    }

    Ok(DeployPlan::Image {
        container: web_container(
            service,
            image.to_string(),
            parse_env_pairs(env_text),
            port,
            None,
            command,
        )?,
    })
}
