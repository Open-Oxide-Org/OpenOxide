/// Keeps `name` unique among the active workspace's rows, skipping the row that `$parameter` names.
macro_rules! unique_name_per_user {
    ($input:ty, $model:ident, $parameter:literal, $message:literal) => {
        impl laravel::validation::ValidatesRequest for $input {
            async fn authorize(request: &laravel::prelude::Request) -> laravel::Result<bool> {
                request.authenticated().await
            }

            async fn rules(
                &self,
                request: &laravel::prelude::Request,
                rules: laravel::validation::Rules,
            ) -> laravel::Result<laravel::validation::Rules> {
                use laravel::validation::{DatabaseRules, Rule};

                let scope = match request.user::<crate::models::User>().await? {
                    Some(user) => crate::models::Workspace::active(&user).await?.scope(),
                    None => crate::models::Scope::of(0, None),
                };
                let current = request.route($parameter).and_then(|id| id.parse::<u64>().ok());
                let unique = Rule::unique($model::name)
                    .filter($crate::in_workspace!($model, scope))
                    .ignore(current)
                    .message($message);

                Ok(rules.field("name", [unique]))
            }
        }
    };
}

pub mod agent_enrollment;
pub mod api;
pub mod api_tokens;
pub mod auth;
pub mod certificates;
pub mod connection_test;
pub mod database_metrics;
pub mod db_studio;
pub mod deployments;
pub mod destinations;
pub mod dns;
pub mod docker;
pub mod environments;
pub mod errors;
pub mod fail2ban;
pub mod files;
pub mod firewall;
pub mod git_providers;
pub mod host_logs;
pub mod infra;
pub mod log_chunks;
pub mod mail_providers;
pub mod mcp;
pub mod notifications;
pub mod packages;
pub mod pagination;
pub mod panel_backups;
pub mod pressure;
pub mod preview;
pub mod processes;
pub mod projects;
pub mod registries;
pub mod schedules;
pub mod server_cleanups;
pub mod servers;
pub mod services;
pub mod settings;
pub mod snapshot;
pub mod ssh_keys;
pub mod swarm;
pub mod swarm_settings;
pub mod systemd;
pub mod tags;
pub mod vault;
pub mod wireguard;
pub mod workflows;
pub mod workspaces;
