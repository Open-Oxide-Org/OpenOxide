//! What an audited action changed, as old and new values.
//!
//! Each model lists its own columns below. A column missing from its list is never recorded, so a
//! new secret cannot leak by being forgotten.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::models::server_cleanup::ServerCleanupSettings;
use crate::models::{
    Certificate, Destination, DnsProvider, DnsRecord, Environment, GitProvider, MailProvider, NotificationChannel,
    PanelBackup, Project, Registry, Schedule, Server, Service, ServiceBackup, ServiceDomain, ServiceMount,
    ServicePatch, ServicePort, ServiceRedirect, ServiceSecurity, SshKey, Tag, User, VaultProvider, Workflow, Workspace,
    WorkspaceInvitation, WorkspaceMember,
};
use crate::services::deploy::named_env_values;
use crate::services::deploy::swarm::SwarmSettings;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditChange {
    Recorded {
        field: String,
        old: Value,
        new: Value,
    },
    /// The field changed, but it is or may hold a secret, so neither value is kept.
    Withheld {
        field: String,
    },
}

impl AuditChange {
    /// What differs between a model as loaded and the same model after its update.
    pub async fn between<M: Audited>(before: &M, after: &M) -> Vec<Self> {
        let mut changes = Vec::new();
        for difference in before.differences(after) {
            changes.push(difference.resolve().await);
        }
        changes
    }

    /// A project's tags are rows of their own rather than a column, so they are compared by name.
    pub fn tags(before: &[Tag], after: &[Tag]) -> Option<Self> {
        let names = |tags: &[Tag]| {
            let mut names: Vec<String> = tags.iter().map(|tag| tag.name.clone()).collect();
            names.sort_unstable();
            names
        };
        let (old, new) = (names(before), names(after));
        (old != new).then(|| Self::Recorded {
            field: "tags".to_string(),
            old: json!(old),
            new: json!(new),
        })
    }
}

/// Which `.env` variables an edit touched. Only their names are kept, never a value.
#[derive(Debug, PartialEq, Serialize)]
pub struct EnvKeyChanges {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
}

impl EnvKeyChanges {
    /// `None` when every variable kept its value.
    pub fn between(before: &str, after: &str) -> Option<Self> {
        let (before, after) = (named_env_values(before), named_env_values(after));
        let changes = Self {
            added: after.keys().filter(|key| !before.contains_key(*key)).cloned().collect(),
            removed: before.keys().filter(|key| !after.contains_key(*key)).cloned().collect(),
            changed: after
                .iter()
                .filter(|(key, value)| before.get(*key).is_some_and(|old| old != *value))
                .map(|(key, _)| key.clone())
                .collect(),
        };
        let untouched = changes.added.is_empty() && changes.removed.is_empty() && changes.changed.is_empty();
        (!untouched).then_some(changes)
    }
}

/// A model whose updates can be written to the audit log.
pub trait Audited {
    fn differences(&self, after: &Self) -> Vec<Difference>;
}

/// The record a foreign key points at, so the log keeps its name rather than a bare id.
#[derive(Clone, Copy)]
pub enum Reference {
    Destination,
    Environment,
    GitProvider,
    Registry,
    Server,
    SshKey,
}

impl Reference {
    async fn name(self, id: Option<u64>) -> Value {
        let Some(id) = id else { return Value::Null };
        let name = match self {
            Self::Destination => Destination::find(id).await.map(|row| row.map(|row| row.name)),
            Self::Environment => Environment::find(id).await.map(|row| row.map(|row| row.name)),
            Self::GitProvider => GitProvider::find(id).await.map(|row| row.map(|row| row.name)),
            Self::Registry => Registry::find(id).await.map(|row| row.map(|row| row.name)),
            Self::Server => Server::find(id).await.map(|row| row.map(|row| row.name)),
            Self::SshKey => SshKey::find(id).await.map(|row| row.map(|row| row.name)),
        };
        Value::String(name.ok().flatten().unwrap_or_else(|| format!("#{id}")))
    }
}

pub enum Difference {
    Known(AuditChange),
    Reference {
        field: &'static str,
        target: Reference,
        old: Option<u64>,
        new: Option<u64>,
    },
}

impl Difference {
    fn shown<T: Serialize>(field: &str, old: &T, new: &T) -> Self {
        Self::Known(match (serde_json::to_value(old), serde_json::to_value(new)) {
            (Ok(old), Ok(new)) => AuditChange::Recorded {
                field: field.to_string(),
                old,
                new,
            },
            _ => AuditChange::Withheld {
                field: field.to_string(),
            },
        })
    }

    /// Addresses may carry credentials. When those are all that changed, only that fact is kept.
    fn url<T: Serialize>(field: &str, old: &T, new: &T) -> Self {
        match Self::shown(field, old, new) {
            Self::Known(AuditChange::Recorded { field, old, new }) => {
                let (old, new) = (without_credentials(old), without_credentials(new));
                Self::Known(if old == new {
                    AuditChange::Withheld { field }
                } else {
                    AuditChange::Recorded { field, old, new }
                })
            }
            other => other,
        }
    }

    fn withheld(field: &str) -> Self {
        Self::Known(AuditChange::Withheld {
            field: field.to_string(),
        })
    }

    async fn resolve(self) -> AuditChange {
        match self {
            Self::Known(change) => change,
            Self::Reference {
                field,
                target,
                old,
                new,
            } => AuditChange::Recorded {
                field: field.to_string(),
                old: target.name(old).await,
                new: target.name(new).await,
            },
        }
    }
}

const HIDDEN: &str = "***";

/// Masks `user:password@`, a token used as the user name, and the query string. The user of a Git
/// SSH address (`git@host:path`) is not a secret and stays.
fn without_credentials(value: Value) -> Value {
    let Value::String(url) = value else { return value };
    let (scheme, rest) = match url.find("://") {
        Some(end) => url.split_at(end + 3),
        None => ("", url.as_str()),
    };
    // The credentials go first: an unescaped password may itself hold a `?` or `#`.
    let (user, address) = match rest.rsplit_once('@') {
        Some((user, address)) if user.contains(':') || !matches!(scheme, "" | "ssh://") => {
            (format!("{HIDDEN}@"), address)
        }
        _ => (String::new(), rest),
    };
    let address = match address.find(['?', '#']) {
        Some(end) => format!("{}{HIDDEN}", &address[..=end]),
        None => address.to_string(),
    };
    Value::String(format!("{scheme}{user}{address}"))
}

/// `shown` columns keep both values, `urls` keep them without credentials, `references` keep the
/// name of the record, and `withheld` keeps only that the column changed. Free text that people put
/// secrets in, such as commands, scripts, labels and config files, belongs in `withheld`.
macro_rules! audited {
    ($model:ident {
        shown: [$($shown:ident),* $(,)?]
        $(, urls: [$($url:ident),* $(,)?])?
        $(, references: [$($reference:ident => $target:ident),* $(,)?])?
        $(, withheld: [$($withheld:ident),* $(,)?])?
        $(, extra: $extra:path)?
        $(,)?
    }) => {
        impl Audited for $model {
            fn differences(&self, after: &Self) -> Vec<Difference> {
                let mut found = Vec::new();
                $(if self.$shown != after.$shown {
                    found.push(Difference::shown(stringify!($shown), &self.$shown, &after.$shown));
                })*
                $($(if self.$url != after.$url {
                    found.push(Difference::url(stringify!($url), &self.$url, &after.$url));
                })*)?
                $($(if self.$reference != after.$reference {
                    found.push(Difference::Reference {
                        field: stringify!($reference),
                        target: Reference::$target,
                        old: self.$reference.into(),
                        new: after.$reference.into(),
                    });
                })*)?
                $($(if self.$withheld != after.$withheld {
                    found.push(Difference::withheld(stringify!($withheld)));
                })*)?
                $(found.extend($extra(self, after));)?
                found
            }
        }
    };
}

audited!(User {
    shown: [name, email],
    withheld: [avatar, password],
});

audited!(Workspace {
    shown: [name],
    withheld: [photo_path],
});

audited!(WorkspaceMember { shown: [role] });

audited!(WorkspaceInvitation {
    shown: [role, status, expires_at],
    withheld: [token],
});

audited!(Project {
    shown: [name, slug, description],
});

audited!(Environment {
    shown: [name, description],
    withheld: [env_vars_encrypted],
});

audited!(Tag {
    shown: [name, color, description],
});

audited!(Service {
    shown: [
        name, description, kind, image, branch, dockerfile_path, compose_type, cpu_limit, memory_limit, db_kind,
        db_name, db_user, deploy_mode, auto_deploy, port, domain, source_type, build_type, build_path,
        drop_archive_name, drop_archive_size, drop_build_path, detected_framework, docker_context_path,
        docker_build_stage, railpack_version, heroku_version, publish_directory, is_static_spa, watch_paths,
        enable_submodules, cpu_reservation, memory_reservation, replicas, external_port, external_grpc_port,
        external_admin_port, sqld_node, enable_namespaces, randomize_names, randomize_suffix, custom_networks,
        detach_default_network, healthcheck_interval, healthcheck_timeout, healthcheck_retries, restart_policy,
        stop_grace_period, log_driver, pull_images, analytics_enabled, swarm_last_update_state,
    ],
    urls: [repo_url, sqld_primary_url, healthcheck_path],
    references: [
        environment_id => Environment,
        server_id => Server,
        git_provider_id => GitProvider,
        ssh_key_id => SshKey,
        registry_id => Registry,
        swarm_registry_id => Registry,
    ],
    withheld: [
        env_vars_encrypted, db_password_encrypted, webhook_token_encrypted, compose_yaml, install_command,
        build_command, start_command, command_args, healthcheck_command, postgres_config, container_labels,
    ],
    extra: swarm_differences,
});

audited!(SwarmSettings {
    shown: [
        mode,
        placement,
        update_config,
        rollback_config,
        restart_policy,
        networks,
        stop_grace_period,
        endpoint_spec,
        ulimits,
        resources,
        pinned_node,
        pinned_node_id,
        pinned_server_id,
        detach_default_network,
    ],
    withheld: [labels, healthcheck, log_driver],
});

/// The settings are one JSON column; comparing them section by section says which one changed.
fn swarm_differences(before: &Service, after: &Service) -> Vec<Difference> {
    if before.swarm_settings == after.swarm_settings {
        return Vec::new();
    }
    match (before.swarm(), after.swarm()) {
        (Ok(before), Ok(after)) => before.differences(&after),
        _ => vec![Difference::withheld("swarm_settings")],
    }
}

audited!(ServiceDomain {
    shown: [
        host,
        path,
        port,
        https,
        certificate_type,
        strip_path,
        internal_path,
        custom_cert_resolver,
        custom_entrypoint,
        middlewares,
        service_name,
    ],
});

audited!(ServicePort {
    shown: [published_port, target_port, protocol, publish_mode],
});

audited!(ServiceMount {
    shown: [mount_type, source, target, read_only],
    withheld: [content],
});

audited!(ServicePatch {
    shown: [operation, path, enabled],
    withheld: [content],
});

audited!(ServiceRedirect {
    shown: [regex, permanent],
    urls: [replacement],
});

audited!(ServiceSecurity {
    shown: [username],
    withheld: [password_hash],
});

audited!(ServiceBackup {
    shown: [
        name, volume_name, prefix, file_name, database_name, compose_service, db_type, db_user, cron_expression,
        keep_latest, turn_off, enabled,
    ],
    references: [destination_id => Destination],
    withheld: [db_password_encrypted],
});

audited!(Schedule {
    shown: [
        name, description, cron_expression, timezone, scope, service_name, shell_type, all_replicas, enabled,
    ],
    references: [server_id => Server],
    withheld: [command, script],
});

audited!(Workflow {
    shown: [name, description, enabled],
    withheld: [trigger, graph, webhook_hash],
});

audited!(Server {
    shown: [
        name, host, port, username, proxy_mode, proxy_acme_email, proxy_https_enabled, proxy_http_redirect,
    ],
    references: [ssh_key_id => SshKey],
    withheld: [agent_token, proxy_config_yml],
});

audited!(SshKey {
    shown: [name, fingerprint],
    withheld: [private_key_encrypted],
});

audited!(Certificate {
    shown: [name, certificate_path, auto_renew, domains, expires_at],
    references: [server_id => Server],
    withheld: [certificate_data, private_key_encrypted],
});

audited!(Registry {
    shown: [name, username],
    urls: [registry_url],
    references: [server_id => Server],
    withheld: [password],
});

audited!(Destination {
    shown: [name, provider, bucket, region, encryption_enabled],
    urls: [endpoint],
    withheld: [access_key, secret_access_key, encryption_key],
});

audited!(GitProvider {
    shown: [name, provider_type, configured],
    urls: [url],
    references: [ssh_key_id => SshKey],
    withheld: [config_json],
});

audited!(DnsProvider {
    shown: [name],
    withheld: [config],
});

audited!(DnsRecord {
    shown: [name, record_type, content, ttl, proxied],
});

audited!(ServerCleanupSettings {
    shown: [enabled, schedule, targets],
});

audited!(VaultProvider {
    shown: [name, namespace],
    urls: [api_url],
    withheld: [auth_token, config_json],
});

audited!(MailProvider {
    shown: [
        name,
        kind,
        smtp_host,
        smtp_port,
        username,
        encryption,
        from_address,
        from_name,
        to_addresses,
        is_default,
    ],
    withheld: [password_encrypted, api_key_encrypted],
});

audited!(NotificationChannel {
    shown: [name, kind, summary, is_default],
    withheld: [config_encrypted],
});

audited!(PanelBackup {
    shown: [prefix, cron_expression, keep_latest, enabled, include_app_key],
    references: [destination_id => Destination],
});
