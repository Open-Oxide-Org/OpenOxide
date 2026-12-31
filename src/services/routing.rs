//! Turns a service's domains into a Traefik file-provider config, so a domain change applies without
//! recreating containers.

use std::time::Duration;

use builder::utils::builder::shared::traefik::to_punycode;
use host_tasks::{
    ComposeFiles, NetworkAttachment, PublishRoutes, PublishRoutesReport, RoutePlan, RoutePublication, RouteTargets,
    RouteUpstream, Secret,
};
use platform::utils::traefik::dynamic::{DynamicConfig, DynamicRouter, RouterTls};
use platform::utils::traefik::entrypoint::{Entrypoint, Scheme};
use platform::utils::traefik::middleware::Middleware;
use platform::utils::traefik::rule::Rule;
use platform::utils::traefik::tls::CertResolver;

use crate::models::{
    CertificateType, ProxyMode, Server, Service, ServiceDomain, ServiceKind, ServiceRedirect, ServiceSecurity,
};
use crate::services::agent::types::{SWARM_NETWORK, TRAEFIK_CONTAINER, TRAEFIK_HOST_DIR, TRAEFIK_NETWORK};
use crate::services::deploy::{compose_plan, container_name, stack_containers, stack_services};
use crate::services::proxy;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::host::Host;
use crate::services::server::tasks;

const TIMEOUT: Duration = Duration::from_secs(60);

pub fn config_file(service_id: u64) -> String {
    format!("{}.yml", container_name(service_id))
}

pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

pub fn valid_path(path: &str) -> bool {
    path.starts_with('/') && !path.contains(['`', '"', '\'']) && !path.chars().any(char::is_whitespace)
}

/// An entrypoint, cert resolver or middleware reference such as `auth@file`.
pub fn valid_reference(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c))
}

/// The path to add in front of a request: repeated and trailing slashes are dropped, and `None`
/// means only the root is left.
pub fn internal_prefix(path: &str) -> Option<String> {
    let segments: Vec<&str> = path
        .trim()
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    (!segments.is_empty()).then(|| format!("/{}", segments.join("/")))
}

/// Redirect and basic auth middlewares, which apply to every domain of a service.
#[derive(Default)]
pub struct Access<'a> {
    pub redirects: &'a [ServiceRedirect],
    pub users: &'a [ServiceSecurity],
}

impl Access<'_> {
    fn middlewares(&self, service_id: u64) -> Vec<Middleware> {
        let prefix = container_name(service_id);
        let auth = (!self.users.is_empty()).then(|| Middleware::BasicAuth {
            name: format!("{prefix}-auth"),
            users: self
                .users
                .iter()
                .map(|user| (user.username.clone(), user.password_hash.clone()))
                .collect(),
        });
        let redirects = self.redirects.iter().map(|redirect| Middleware::RedirectRegex {
            name: format!("{prefix}-redirect-{}", redirect.id),
            regex: redirect.regex.clone(),
            replacement: redirect.replacement.clone(),
            permanent: redirect.permanent,
        });
        auth.into_iter().chain(redirects).collect()
    }
}

/// The file for the domains paired with the container each one reaches. Domains whose host or path
/// cannot be written into a rule are left out; `None` when nothing remains.
pub fn render(service_id: u64, routes: &[(&ServiceDomain, String)], access: &Access<'_>) -> Option<String> {
    let mut config = DynamicConfig::new();

    for (domain, upstream) in routes {
        let path = match domain.path.trim() {
            "" => "/",
            path => path,
        };
        if !valid_host(&domain.host) || !valid_path(path) {
            continue;
        }
        let name = format!("{}-{}", container_name(service_id), domain.id);
        let mut rule = Rule::host(to_punycode(&domain.host));
        if path != "/" {
            rule = rule.and(Rule::path_prefix(path));
        }

        let mut chain: Vec<String> = Vec::new();
        for middleware in access.middlewares(service_id) {
            chain.push(middleware.reference());
            config.add_middleware(&middleware);
        }
        let entrypoint = domain.custom_entrypoint.as_deref().filter(|name| !name.is_empty());
        let listen = match entrypoint {
            Some(name) => Entrypoint::custom(name),
            None if domain.https => Entrypoint::WebSecure,
            None => Entrypoint::Web,
        };
        let mut router = DynamicRouter::new(&rule, &name).entrypoint(listen);
        if domain.strip_path && path != "/" {
            let strip = Middleware::StripPrefix {
                name: format!("{name}-strip"),
                prefixes: vec![path.to_string()],
            };
            chain.push(strip.reference());
            config.add_middleware(&strip);
        }
        if let Some(internal) = domain.internal_path.as_deref().and_then(internal_prefix)
            && valid_path(&internal)
        {
            let prefix = Middleware::AddPrefix {
                name: format!("{name}-prefix"),
                prefix: internal,
            };
            chain.push(prefix.reference());
            config.add_middleware(&prefix);
        }
        let custom = domain.middlewares.as_deref().unwrap_or_default();
        chain.extend(custom.split(',').filter(|name| !name.is_empty()).map(str::to_string));
        router = router.middlewares(chain);
        if domain.https {
            router = router.tls(match domain.certificate_type {
                CertificateType::LetsEncrypt => RouterTls::CertResolver(CertResolver::LetsEncrypt),
                CertificateType::Custom => match domain.custom_cert_resolver.as_deref() {
                    Some(resolver) if !resolver.is_empty() => {
                        RouterTls::CertResolver(CertResolver::Custom(resolver.into()))
                    }
                    _ => RouterTls::Default,
                },
                CertificateType::None => RouterTls::Default,
            });
        }
        // A custom entrypoint is the only one the domain listens on, so there is nothing to redirect.
        if domain.https && entrypoint.is_none() {
            let redirect = Middleware::RedirectScheme {
                name: format!("{name}-https"),
                scheme: Scheme::Https,
                permanent: false,
            };
            config.add_middleware(&redirect);
            // HTTP-01 validation must reach Traefik's challenge handler over plain HTTP.
            let redirect_rule = rule
                .clone()
                .and(Rule::path_prefix("/.well-known/acme-challenge/").negate());
            config.add_router(
                redirect.reference(),
                DynamicRouter::new(redirect_rule, &name)
                    .entrypoint(Entrypoint::Web)
                    .middleware(redirect.reference()),
            );
        }
        config.add_router(&name, router);
        config.add_service(&name, format!("http://{upstream}:{}", domain.port));
    }

    config.has_routers().then(|| config.render()).flatten()
}

/// Joins a container to `network`, which it may already be on.
async fn connect(executor: &ServerExecutor, network: &str, container: &str) -> Result<(), String> {
    Host::over(Some(executor), &executor.builders(TIMEOUT))
        .deploy()
        .connect_network(network.to_string(), container.to_string())
        .await
        .map_err(String::from)
}

/// The network standalone containers join so this server's Traefik can reach them: Swarm services
/// cannot join a bridge, so a Traefik that runs as one needs them on the attachable overlay.
fn proxy_network(server: &Server) -> &'static str {
    match server.proxy_runtime() {
        ProxyMode::SwarmService => SWARM_NETWORK,
        ProxyMode::Container => TRAEFIK_NETWORK,
    }
}

/// Whether a Swarm workload can be reached by this server's Traefik. A Traefik service is on the
/// overlay already; a container is attached to it, which the attachable overlay allows.
async fn attach_traefik(server: &Server, executor: &ServerExecutor) -> Result<(), String> {
    if server.proxy_runtime() == ProxyMode::SwarmService {
        return Ok(());
    }
    connect(executor, SWARM_NETWORK, TRAEFIK_CONTAINER).await
}

/// Whether `stack`'s Swarm service joined the shared overlay; without it Traefik cannot resolve its name.
async fn on_swarm_network(executor: &ServerExecutor, service: &str) -> bool {
    let docker = executor.docker(TIMEOUT);
    let (Ok(network), Ok(inspect)) = (
        docker.networks().inspect(SWARM_NETWORK).await,
        docker.services().inspect(service).await,
    ) else {
        return false;
    };
    inspect.spec.task_template["Networks"]
        .as_array()
        .is_some_and(|networks| {
            networks
                .iter()
                .any(|attached| attached["Target"] == network.id.as_str())
        })
}

fn off_overlay_note(service: &str) -> String {
    format!(
        "{service} is not on the {SWARM_NETWORK} network; add it as an external network of that service so Traefik can reach it."
    )
}

/// The Swarm DNS name `{stack}_{service}` for a stack service: the one the domain names, or the only one.
async fn stack_upstream(
    executor: &ServerExecutor,
    stack: &str,
    wanted: Option<&str>,
    notes: &mut Vec<String>,
) -> Result<Option<String>, String> {
    let names = stack_services(&executor.docker(TIMEOUT), stack)
        .await
        .map_err(|error| format!("docker stack services failed: {error}"))?;
    let found = match wanted {
        Some(wanted) => names.iter().find(|name| name.as_str() == format!("{stack}_{wanted}")),
        None => names.first().filter(|_| names.len() == 1),
    };
    let Some(found) = found else {
        return Ok(None);
    };
    if !on_swarm_network(executor, found).await {
        notes.push(off_overlay_note(found));
    }
    Ok(Some(found.clone()))
}

/// Pairs each domain with the container it reaches, connecting that container to the proxy network.
/// Swarm workloads are reached by name on the overlay instead, so nothing is connected for them.
async fn upstreams<'a>(
    service: &Service,
    server: &Server,
    ingress: &ServerExecutor,
    control: &ServerExecutor,
    domains: &'a [ServiceDomain],
    notes: &mut Vec<String>,
) -> Result<Vec<(&'a ServiceDomain, String)>, String> {
    let network = proxy_network(server);
    if service.kind != ServiceKind::Compose {
        let name = container_name(service.id);
        if service.on_swarm() {
            if let Err(error) = attach_traefik(server, ingress).await {
                notes.push(swarm_unreachable_note(&error));
            }
            return Ok(domains.iter().map(|domain| (domain, name.clone())).collect());
        }
        // Not deployed yet is fine: the deployment creates the container on the network.
        if let Err(error) = connect(ingress, network, &name).await {
            notes.push(format!("{name} is not on the proxy network yet: {error}"));
        }
        return Ok(domains.iter().map(|domain| (domain, name.clone())).collect());
    }

    let stack = compose_plan(service, "")?;
    if stack.stack {
        // Tasks are read from this server's own containers, services from the manager.
        let docker = ingress.docker(TIMEOUT);
        let swarm_dns = server.swarm_role.is_some();
        if swarm_dns && let Err(error) = attach_traefik(server, ingress).await {
            notes.push(swarm_unreachable_note(&error));
        }
        let mut routes = Vec::new();
        for domain in domains {
            let wanted = domain
                .service_name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty());
            if swarm_dns && let Some(upstream) = stack_upstream(control, &stack.project, wanted, notes).await? {
                routes.push((domain, upstream));
                continue;
            }
            let found = stack_containers(&docker, &stack.project, wanted)
                .await
                .map_err(|error| format!("docker ps failed: {error}"))?;
            let Some(container) = found.into_iter().next() else {
                notes.push(format!(
                    "{} is not routed yet: no task of its service is running on this server",
                    domain.host
                ));
                continue;
            };
            connect(ingress, network, &container).await?;
            routes.push((domain, container));
        }
        return Ok(routes);
    }
    let containers = ingress
        .docker(TIMEOUT)
        .compose()
        .ps()
        .project(stack.project)
        .file(stack.file)
        .env_file(stack.env_path)
        .list()
        .await
        .map_err(|error| format!("docker compose ps failed: {error}"))?;

    let mut routes = Vec::new();
    for domain in domains {
        let wanted = domain
            .service_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let found = match wanted {
            Some(wanted) => containers.iter().find(|container| container.service == wanted),
            None => containers.first().filter(|_| containers.len() == 1),
        };
        let Some(container) = found else {
            let available: Vec<&str> = containers.iter().map(|c| c.service.as_str()).collect();
            notes.push(format!(
                "{} is not routed: set its compose service to one of {available:?}",
                domain.host
            ));
            continue;
        };
        connect(ingress, network, &container.name).await?;
        routes.push((domain, container.name.clone()));
    }
    Ok(routes)
}

fn swarm_unreachable_note(error: &str) -> String {
    format!("Swarm workload but Traefik is not attached to {SWARM_NETWORK}: {error}")
}

/// Warnings about settings the server's proxy cannot honour.
pub fn proxy_notes(server: &Server, domains: &[ServiceDomain]) -> Vec<String> {
    let mut notes = Vec::new();
    if !server.proxy_https_enabled && domains.iter().any(|domain| domain.https) {
        notes.push("HTTPS is disabled on this server's proxy, so HTTPS domains will not respond.".to_string());
    }
    let wants_acme = domains
        .iter()
        .any(|domain| domain.https && domain.certificate_type == CertificateType::LetsEncrypt);
    if wants_acme
        && server
            .proxy_acme_email
            .as_deref()
            .is_none_or(|email| email.trim().is_empty())
    {
        notes.push("Set an ACME email on the server's proxy to issue Let's Encrypt certificates.".to_string());
    }
    notes
}

/// Deletes the service's route file from the host behind `executor`, if it has one.
pub async fn remove(service_id: u64, executor: &ServerExecutor) -> Result<(), String> {
    proxy::remove_dynamic(executor, &config_file(service_id)).await
}

async fn domains_of(service: &Service) -> Result<Vec<ServiceDomain>, String> {
    ServiceDomain::query()
        .filter(ServiceDomain::service_id.eq(service.id))
        .order_by(ServiceDomain::id.asc())
        .get()
        .await
        .map_err(|error| error.to_string())
}

async fn access_rules(service: &Service) -> Result<(Vec<ServiceRedirect>, Vec<ServiceSecurity>), String> {
    // Compose stacks have no redirect or basic auth settings.
    if service.kind != ServiceKind::App {
        return Ok(Default::default());
    }
    let redirects = ServiceRedirect::query()
        .filter(ServiceRedirect::service_id.eq(service.id))
        .order_by(ServiceRedirect::id.asc())
        .get()
        .await
        .map_err(|error| error.to_string())?;
    let users = ServiceSecurity::query()
        .filter(ServiceSecurity::service_id.eq(service.id))
        .order_by(ServiceSecurity::id.asc())
        .get()
        .await
        .map_err(|error| error.to_string())?;
    Ok((redirects, users))
}

fn routing_note<'a>(domains: impl Iterator<Item = &'a ServiceDomain>) -> String {
    let hosts: Vec<&str> = domains.map(|domain| domain.host.as_str()).collect();
    format!("Routing {} through the proxy", hosts.join(", "))
}

/// What [`sync`] would do for a standalone container, decided before the container exists so that
/// its host can do it as part of the deployment.
pub struct ContainerRoutes {
    /// Joined by the container; `None` without domains.
    pub network: Option<&'static str>,
    pub file: String,
    /// `None` removes the file.
    pub config: Option<String>,
    /// Said once the file is written.
    pub routed: Option<String>,
    pub warnings: Vec<String>,
}

pub async fn container_routes(service: &Service, server: &Server) -> Result<ContainerRoutes, String> {
    let domains = domains_of(service).await?;
    let mut planned = ContainerRoutes {
        network: None,
        file: config_file(service.id),
        config: None,
        routed: None,
        warnings: Vec::new(),
    };
    if domains.is_empty() {
        return Ok(planned);
    }
    let (redirects, users) = access_rules(service).await?;
    let access = Access {
        redirects: &redirects,
        users: &users,
    };
    let name = container_name(service.id);
    let routes: Vec<_> = domains.iter().map(|domain| (domain, name.clone())).collect();
    planned.network = Some(proxy_network(server));
    planned.config = render(service.id, &routes, &access);
    planned.routed = planned.config.is_some().then(|| routing_note(domains.iter()));
    planned.warnings = proxy_notes(server, &domains);
    Ok(planned)
}

/// A route as its host is told to publish it, with what to say once it has.
pub(crate) struct PlannedRoutes {
    pub plan: RoutePlan,
    /// The standalone container joining the proxy network.
    container: String,
    warnings: Vec<String>,
    routed: Option<String>,
}

impl PlannedRoutes {
    /// What the user should know; `None` when the host left the route to the panel.
    pub fn notes(&self, report: &PublishRoutesReport) -> Option<Vec<String>> {
        let PublishRoutesReport::Published {
            networks,
            attach_error,
            off_overlay,
        } = report
        else {
            return None;
        };
        let mut notes = self.warnings.clone();
        notes.extend(attach_error.as_deref().map(swarm_unreachable_note));
        notes.extend(off_overlay.iter().map(|service| off_overlay_note(service)));
        notes.extend(networks.iter().filter_map(|joined| {
            let error = joined.error.as_ref()?;
            Some(format!("{} is not on the proxy network yet: {error}", self.container))
        }));
        notes.extend(self.routed.clone());
        Some(notes)
    }
}

/// Everything [`sync`] would do, decided here so that the service's host can do it in one task.
/// `None` when it takes more than that one machine: a stack's services are read from a manager
/// that is another server.
pub(crate) async fn plan_routes(
    service: &Service,
    server: &Server,
    manages: bool,
) -> Result<Option<PlannedRoutes>, String> {
    let domains = domains_of(service).await?;
    let name = container_name(service.id);
    let mut planned = PlannedRoutes {
        plan: RoutePlan {
            publication: RoutePublication {
                networks: Vec::new(),
                dir: format!("{TRAEFIK_HOST_DIR}/dynamic"),
                file: config_file(service.id),
                config: None,
                proxy: None,
            },
            targets: RouteTargets::Nothing,
            bridge: None,
            attach: None,
        },
        container: name.clone(),
        warnings: Vec::new(),
        routed: None,
    };
    if domains.is_empty() {
        return Ok(Some(planned));
    }

    let network = proxy_network(server);
    let attach = (server.proxy_runtime() != ProxyMode::SwarmService).then(|| NetworkAttachment {
        network: SWARM_NETWORK.to_string(),
        container: TRAEFIK_CONTAINER.to_string(),
    });
    let upstreams = || {
        domains
            .iter()
            .map(|domain| RouteUpstream {
                placeholder: placeholder(domain),
                service: domain
                    .service_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string),
            })
            .collect()
    };
    let mut joins = true;
    let mut known = None;
    if service.kind != ServiceKind::Compose {
        known = Some(name.clone());
        planned.plan.targets = RouteTargets::Container { name };
        if service.on_swarm() {
            joins = false;
            planned.plan.attach = attach;
        }
    } else {
        let stack = compose_plan(service, "")?;
        if stack.stack {
            let dns = server.swarm_role.is_some();
            if dns && !manages {
                return Ok(None);
            }
            planned.plan.attach = attach.filter(|_| dns);
            planned.plan.targets = RouteTargets::Stack {
                stack: stack.project,
                overlay: SWARM_NETWORK.to_string(),
                dns,
                upstreams: upstreams(),
            };
        } else {
            planned.plan.targets = RouteTargets::Compose {
                files: ComposeFiles {
                    project: stack.project,
                    file: stack.file,
                    env_path: stack.env_path,
                },
                upstreams: upstreams(),
            };
        }
    }

    let (redirects, users) = access_rules(service).await?;
    let access = Access {
        redirects: &redirects,
        users: &users,
    };
    let routes: Vec<_> = domains
        .iter()
        .map(|domain| (domain, known.clone().unwrap_or_else(|| placeholder(domain))))
        .collect();
    let config = render(service.id, &routes, &access);
    planned.routed = config.is_some().then(|| routing_note(domains.iter()));
    planned.warnings = proxy_notes(server, &domains);
    planned.plan.publication.config = config.map(Secret::new);
    planned.plan.publication.proxy = Some(proxy::health_check(server));
    planned.plan.publication.networks = joins.then(|| network.to_string()).into_iter().collect();
    planned.plan.bridge = Some(TRAEFIK_NETWORK.to_string());
    Ok(Some(planned))
}

/// Stands in the route file for a container only the host can name.
fn placeholder(domain: &ServiceDomain) -> String {
    format!("upstream-{}.openoxide.invalid", domain.id)
}

/// The whole of [`sync`] as one task. `None` when the host cannot take it, or the route needs more
/// than it does: the proxy set up, or a domain explained.
async fn publish_on_host(
    service: &Service,
    server: &Server,
    ingress: &ServerExecutor,
    control: &ServerExecutor,
) -> Result<Option<Vec<String>>, String> {
    if !tasks::takes_tasks(ingress).await {
        return Ok(None);
    }
    let manages = ingress.host_ref().server_id == control.host_ref().server_id;
    let Some(planned) = plan_routes(service, server, manages).await? else {
        return Ok(None);
    };
    let task = PublishRoutes {
        plan: planned.plan.clone(),
    };
    let done = tasks::on_link(ingress, &task.into(), laravel::str::random(32), &mut |_| {}).await?;
    let Some(report) = done else {
        return Ok(None);
    };
    let report = serde_json::from_value(report).map_err(|error| format!("Unreadable task report: {error}"))?;
    Ok(planned.notes(&report))
}

/// Brings the proxy in line with the service's domains and returns what the user should know.
/// `ingress` is the service's own server, whose Traefik serves the domains; `control` runs cluster
/// commands and is the same host outside a Swarm.
pub async fn sync(
    service: &Service,
    ingress: &ServerExecutor,
    control: &ServerExecutor,
) -> Result<Vec<String>, String> {
    let domains = domains_of(service).await?;
    let file = config_file(service.id);
    if domains.is_empty() {
        proxy::remove_dynamic(ingress, &file).await?;
        return Ok(Vec::new());
    }

    let server = Server::find_or_fail(service.server_id.unwrap_or_default())
        .await
        .map_err(|error| error.to_string())?;
    if let Some(notes) = publish_on_host(service, &server, ingress, control).await? {
        return Ok(notes);
    }
    let mut notes = proxy_notes(&server, &domains);
    proxy::ensure(&server).await?;
    let routes = upstreams(service, &server, ingress, control, &domains, &mut notes).await?;
    let (redirects, users) = access_rules(service).await?;
    let access = Access {
        redirects: &redirects,
        users: &users,
    };
    match render(service.id, &routes, &access) {
        Some(config) => {
            proxy::write_dynamic(ingress, &file, &config).await?;
            notes.push(routing_note(routes.iter().map(|(domain, _)| *domain)));
        }
        None => proxy::remove_dynamic(ingress, &file).await?,
    }
    Ok(notes)
}
