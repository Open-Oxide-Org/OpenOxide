use std::collections::BTreeMap;

use os::docker::core::Port;

use super::container::{check_image, command_words, cpu_limit, port_number};
use super::{ContainerPlan, DeployPlan, Publish, container_name, data_dir, memory_limit, non_blank};
use crate::models::Service;
use crate::services::agent::types::TRAEFIK_NETWORK;
use crate::services::deploy::engine::{Engine, Sqld};
use crate::services::deploy::options::RuntimeOptions;
use crate::services::deploy::secrets::parse_env_pairs;

pub(super) fn plan(service: &Service, env_text: &str) -> Result<DeployPlan, String> {
    let id = service.id;
    let name = container_name(id);
    let engine = Engine::of(service.db_kind.as_deref(), service.image.as_deref())?;
    let image = non_blank(&service.image).map_or_else(|| engine.default_image().to_string(), str::to_string);
    check_image(&image)?;
    let password = service.db_password_encrypted.as_ref().map(|password| password.as_str());
    let password = password.filter(|password| !password.is_empty());
    let user = service.db_user.as_deref().filter(|user| !user.is_empty());
    let db_name = service.db_name.as_deref().filter(|name| !name.is_empty());

    let sqld = matches!(engine, Engine::LibSql)
        .then(|| Sqld::of(service))
        .transpose()?;
    let mut env: BTreeMap<_, _> = engine.env(user, password, db_name).into_iter().collect();
    if let Some(sqld) = &sqld {
        env.extend(sqld.env(user, password));
    }
    env.extend(parse_env_pairs(env_text));

    // Only an explicit external port takes a host port; everything else uses the Docker network.
    let publish = match service.external_port {
        Some(external) => Some(Publish {
            host_ip: None,
            host: port_number(external)?,
            container: engine.port(),
        }),
        None => None,
    };
    let data_dir = data_dir(id);
    let mut options = RuntimeOptions::default();
    let mut entrypoint = None;
    let command = match &sqld {
        Some(sqld) => {
            for (external, container) in [
                (service.external_grpc_port, Sqld::GRPC_PORT),
                (service.external_admin_port, Sqld::ADMIN_PORT),
            ] {
                if let Some(external) = external {
                    options.ports.push(Port::tcp(port_number(external)?, container));
                }
            }
            entrypoint = Some("/bin/sh");
            sqld.command(non_blank(&service.start_command), non_blank(&service.command_args))
        }
        None => {
            let mut command = match non_blank(&service.start_command) {
                Some(start) => engine.keep_auth(command_words(start)?, password),
                None => engine.command(password),
            };
            if let Some(arguments) = non_blank(&service.command_args) {
                command.extend(command_words(arguments)?);
            }
            engine.with_query_insights(&image, command)
        }
    };

    Ok(DeployPlan::Database {
        postgres: matches!(engine, Engine::Postgres),
        container: Box::new(ContainerPlan {
            name,
            service_id: id,
            env,
            publish,
            network: Some(TRAEFIK_NETWORK),
            mount: Some((data_dir.clone(), engine.data_path().to_string())),
            entrypoint,
            command,
            memory: memory_limit(service.memory_limit.as_deref())?,
            cpus: cpu_limit(service.cpu_limit.as_deref())?,
            image,
            options,
            swarm: None,
        }),
        data_dir,
    })
}
