use laravel::auth::Authenticated;
use laravel::hash;
use laravel::http::Json;
use laravel::model::{create, update};
use laravel::prelude::*;
use laravel::validation::invalid;

use crate::actions;
use crate::actions::domains::sync_routes;
use crate::events::AuditRecorded;
use crate::http::dto::log_chunks::LogChunkQuery;
use crate::http::dto::schedules::SetEnabled;
use crate::http::dto::services::{
    SaveServiceBackup, SaveServiceDomain, SaveServiceMount, SaveServicePort, SaveServiceRedirect, SaveServiceSchedule,
    SaveServiceSecurity, UpdateServiceSecurity,
};
use crate::http::handlers::projects::services as service_handlers;
use crate::models::{
    AuditChange, ProxyStatus, Schedule, SchedulePolicy, Server, Service, ServiceBackup, ServiceDomain, ServiceMount,
    ServicePolicy, ServicePort, ServiceRedirect, ServiceSecurity, User,
};
use crate::services::dns::Dns;
use crate::services::log_files::{self, LogChunk};

async fn load_service_for_update(user: &User, service_id: u64) -> laravel::Result<Service> {
    let service = Service::query().with(Service::project).find_or_fail(service_id).await?;
    user.authorize(ServicePolicy::update, &service).await?;
    Ok(service)
}

fn ensure_belongs_to(schedule: &Schedule, service: &Service) -> laravel::Result<()> {
    if schedule.service_id != Some(service.id) {
        return Err(laravel::abort(404));
    }
    Ok(())
}

pub async fn store_domain(
    Authenticated(user): Authenticated<User>,
    service: Service,
    gateway: Inject<Dns>,
    Valid(mut form): Valid<SaveServiceDomain>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    form.port = form.port.clamp(1, 65535);
    let saved = actions::domains::create(&user, &service, &gateway, &form).await?;

    let proxy = match service.server_id {
        Some(id) => Server::find(id).await?.map(|server| server.proxy_status),
        None => None,
    };
    let status = match proxy {
        Some(ProxyStatus::Stopped | ProxyStatus::Error) => {
            "Domain added, but the proxy on this server is not running. Start it under Infra to route traffic."
        }
        _ => "Domain added.",
    };
    let status = match saved.dns_note {
        Some(note) => format!("{status} {note}"),
        None => status.to_string(),
    };

    Ok(redirect!(service_handlers::show, &service).with("status", status))
}

pub async fn update_domain(
    Authenticated(user): Authenticated<User>,
    domain: ServiceDomain,
    gateway: Inject<Dns>,
    Valid(mut form): Valid<SaveServiceDomain>,
) -> laravel::Result<Redirect> {
    let domain = ServiceDomain::find_or_fail(domain.id).await?;
    let service = load_service_for_update(&user, domain.service_id).await?;
    form.port = form.port.clamp(1, 65535);
    let saved = actions::domains::update(&user, &service, &gateway, domain, &form).await?;

    let status = match saved.dns_note {
        Some(note) => format!("Domain updated. {note}"),
        None => "Domain updated.".to_string(),
    };

    Ok(redirect!(service_handlers::show, &service).with("status", status))
}

pub async fn destroy_domain(
    Authenticated(user): Authenticated<User>,
    domain: ServiceDomain,
) -> laravel::Result<Redirect> {
    let domain = ServiceDomain::find_or_fail(domain.id).await?;
    let service = load_service_for_update(&user, domain.service_id).await?;
    actions::domains::delete(&user, &service, domain).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Domain removed."))
}

pub async fn store_security(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServiceSecurity>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    if form.username.contains(':') {
        invalid!(username => "Username cannot contain a colon.");
    }
    let taken = ServiceSecurity::query()
        .filter(ServiceSecurity::service_id.eq(service.id) & ServiceSecurity::username.eq(form.username.as_str()))
        .exists()
        .await?;
    if taken {
        invalid!(username => "This username already exists.");
    }

    let password_hash = hash::make(&form.password).await?;
    create!(ServiceSecurity {
        service_id: service.id,
        username: &form.username,
        password_hash: password_hash.into_string(),
    })
    .await?;
    sync_routes(&service).await?;

    AuditRecorded::emit(
        &user,
        "service.security_added",
        "deployments",
        "service",
        Some(&service.name),
        Some(&form.username),
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Basic auth user added."))
}

pub async fn update_security(
    Authenticated(user): Authenticated<User>,
    security: ServiceSecurity,
    Valid(form): Valid<UpdateServiceSecurity>,
) -> laravel::Result<Redirect> {
    let mut security = ServiceSecurity::find_or_fail(security.id).await?;
    let service = load_service_for_update(&user, security.service_id).await?;
    if form.username.contains(':') {
        invalid!(username => "Username cannot contain a colon.");
    }
    let taken = ServiceSecurity::query()
        .filter(
            ServiceSecurity::service_id.eq(service.id)
                & ServiceSecurity::username.eq(form.username.as_str())
                & ServiceSecurity::id.ne(security.id),
        )
        .exists()
        .await?;
    if taken {
        invalid!(username => "This username already exists.");
    }

    let password_hash = match form.password.as_deref().filter(|password| !password.is_empty()) {
        Some(password) => hash::make(password).await?.into_string(),
        None => security.password_hash.clone(),
    };
    let before = security.clone();
    update!(security {
        username: &form.username,
        password_hash: &password_hash,
    })
    .await?;
    sync_routes(&service).await?;

    AuditRecorded::emit_changed(
        &user,
        "service.security_updated",
        "deployments",
        "service",
        Some(&service.name),
        Some(&form.username),
        AuditChange::between(&before, &security).await,
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Basic auth user updated."))
}

pub async fn destroy_security(
    Authenticated(user): Authenticated<User>,
    security: ServiceSecurity,
) -> laravel::Result<Redirect> {
    let security = ServiceSecurity::find_or_fail(security.id).await?;
    let service = load_service_for_update(&user, security.service_id).await?;
    let username = security.username.clone();
    security.delete().await?;
    sync_routes(&service).await?;

    AuditRecorded::emit(
        &user,
        "service.security_deleted",
        "deployments",
        "service",
        Some(&service.name),
        Some(&username),
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Basic auth user removed."))
}

pub async fn store_port(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServicePort>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    actions::ports::create(&user, &service, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Port mapping added."))
}

pub async fn update_port(
    Authenticated(user): Authenticated<User>,
    port: ServicePort,
    Valid(form): Valid<SaveServicePort>,
) -> laravel::Result<Redirect> {
    let port = ServicePort::find_or_fail(port.id).await?;
    let service = load_service_for_update(&user, port.service_id).await?;
    actions::ports::update(&user, port, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Port mapping updated."))
}

pub async fn destroy_port(Authenticated(user): Authenticated<User>, port: ServicePort) -> laravel::Result<Redirect> {
    let port = ServicePort::find_or_fail(port.id).await?;
    let service = load_service_for_update(&user, port.service_id).await?;
    actions::ports::delete(&user, port).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Port mapping removed."))
}

pub async fn store_mount(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServiceMount>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    actions::mounts::create(&user, &service, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Volume / mount added."))
}

pub async fn update_mount(
    Authenticated(user): Authenticated<User>,
    mount: ServiceMount,
    Valid(form): Valid<SaveServiceMount>,
) -> laravel::Result<Redirect> {
    let mount = ServiceMount::find_or_fail(mount.id).await?;
    let service = load_service_for_update(&user, mount.service_id).await?;
    actions::mounts::update(&user, &service, mount, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Volume / mount updated."))
}

pub async fn destroy_mount(Authenticated(user): Authenticated<User>, mount: ServiceMount) -> laravel::Result<Redirect> {
    let mount = ServiceMount::find_or_fail(mount.id).await?;
    let service = load_service_for_update(&user, mount.service_id).await?;
    actions::mounts::delete(&user, mount).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Volume / mount removed."))
}

pub async fn store_redirect(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServiceRedirect>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;

    create!(ServiceRedirect {
        service_id: service.id,
        regex: &form.regex,
        replacement: &form.replacement,
        permanent: form.permanent,
    })
    .await?;
    sync_routes(&service).await?;

    AuditRecorded::emit(
        &user,
        "service.redirect_added",
        "deployments",
        "service",
        Some(&service.name),
        Some(&form.regex),
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Redirect added."))
}

pub async fn update_redirect(
    Authenticated(user): Authenticated<User>,
    redirect_row: ServiceRedirect,
    Valid(form): Valid<SaveServiceRedirect>,
) -> laravel::Result<Redirect> {
    let mut redirect_row = ServiceRedirect::find_or_fail(redirect_row.id).await?;
    let service = load_service_for_update(&user, redirect_row.service_id).await?;
    let service_id = redirect_row.service_id;
    let regex = form.regex.clone();

    let before = redirect_row.clone();
    update!(redirect_row {
        regex: &regex,
        replacement: &form.replacement,
        permanent: form.permanent,
    })
    .await?;
    sync_routes(&service).await?;

    AuditRecorded::emit_changed(
        &user,
        "service.redirect_updated",
        "deployments",
        "service_redirect",
        Some(&regex),
        None,
        AuditChange::between(&before, &redirect_row).await,
    )
    .await;

    Ok(redirect!(service_handlers::show, service_id).with("status", "Redirect updated."))
}

pub async fn destroy_redirect(
    Authenticated(user): Authenticated<User>,
    redirect_row: ServiceRedirect,
) -> laravel::Result<Redirect> {
    let redirect_row = ServiceRedirect::find_or_fail(redirect_row.id).await?;
    let service = load_service_for_update(&user, redirect_row.service_id).await?;
    let service_id = redirect_row.service_id;
    let regex = redirect_row.regex.clone();
    redirect_row.delete().await?;
    sync_routes(&service).await?;

    AuditRecorded::emit(
        &user,
        "service.redirect_deleted",
        "deployments",
        "service_redirect",
        Some(&regex),
        None,
    )
    .await;

    Ok(redirect!(service_handlers::show, service_id).with("status", "Redirect removed."))
}

pub async fn store_backup(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServiceBackup>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    actions::backups::create_rule(&user, &service, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Backup schedule created."))
}

pub async fn update_backup(
    Authenticated(user): Authenticated<User>,
    backup: ServiceBackup,
    Valid(form): Valid<SaveServiceBackup>,
) -> laravel::Result<Redirect> {
    let backup = ServiceBackup::find_or_fail(backup.id).await?;
    let service = load_service_for_update(&user, backup.service_id).await?;
    actions::backups::update_rule(&user, &service, backup, &form).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Backup schedule updated."))
}

pub async fn update_backup_enabled(
    Authenticated(user): Authenticated<User>,
    backup: ServiceBackup,
    Valid(form): Valid<SetEnabled>,
) -> laravel::Result<Redirect> {
    let backup = ServiceBackup::find_or_fail(backup.id).await?;
    let service = load_service_for_update(&user, backup.service_id).await?;
    actions::backups::set_enabled(&user, backup, form.enabled).await?;

    let status = if form.enabled {
        "Backup enabled."
    } else {
        "Backup paused."
    };
    Ok(redirect!(service_handlers::show, &service).with("status", status))
}

pub async fn run_backup(Authenticated(user): Authenticated<User>, backup: ServiceBackup) -> laravel::Result<Redirect> {
    let backup = ServiceBackup::find_or_fail(backup.id).await?;
    let service = load_service_for_update(&user, backup.service_id).await?;
    actions::backups::run(&user, &backup).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Backup queued."))
}

pub async fn destroy_backup(
    Authenticated(user): Authenticated<User>,
    backup: ServiceBackup,
) -> laravel::Result<Redirect> {
    let backup = ServiceBackup::find_or_fail(backup.id).await?;
    let service = load_service_for_update(&user, backup.service_id).await?;
    actions::backups::delete_rule(&user, backup).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Backup schedule removed."))
}

pub async fn store_schedule(
    Authenticated(user): Authenticated<User>,
    service: Service,
    Valid(form): Valid<SaveServiceSchedule>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    let name = form.name.as_str();
    let service_name = actions::schedules::container_target(Some(service.id), form.service_name.as_deref())?;
    create!(Schedule {
        user_id: user.id,
        workspace_id: user.active_workspace_id,
        service_id: Some(service.id),
        name: name,
        cron_expression: &form.cron_expression,
        description: form.description.as_deref(),
        timezone: form.timezone.as_deref(),
        command: &form.command,
        service_name: service_name,
        shell_type: form.shell_type.unwrap_or_default(),
        all_replicas: form.all_replicas.unwrap_or_default(),
        enabled: form.enabled,
    })
    .await?;

    AuditRecorded::emit(
        &user,
        "schedule.created",
        "deployments",
        "schedule",
        Some(name),
        Some(&form.cron_expression),
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Cron job created."))
}

pub async fn update_schedule(
    Authenticated(user): Authenticated<User>,
    service: Service,
    mut schedule: Schedule,
    Valid(form): Valid<SaveServiceSchedule>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    ensure_belongs_to(&schedule, &service)?;
    user.authorize(SchedulePolicy::update, &schedule).await?;
    let service_name = actions::schedules::container_target(Some(service.id), form.service_name.as_deref())?;

    let shell_type = form.shell_type.unwrap_or(schedule.shell_type);

    let before = schedule.clone();
    update!(schedule {
        name: &form.name,
        cron_expression: &form.cron_expression,
        description: form.description.as_deref(),
        timezone: form.timezone.as_deref(),
        command: &form.command,
        service_name: service_name,
        shell_type: shell_type,
        all_replicas: form.all_replicas.unwrap_or(schedule.all_replicas),
        enabled: form.enabled,
    })
    .await?;

    AuditRecorded::emit_changed(
        &user,
        "schedule.updated",
        "deployments",
        "schedule",
        Some(&form.name),
        Some(&form.cron_expression),
        AuditChange::between(&before, &schedule).await,
    )
    .await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Cron job updated."))
}

pub async fn update_schedule_enabled(
    Authenticated(user): Authenticated<User>,
    service: Service,
    mut schedule: Schedule,
    Valid(form): Valid<SetEnabled>,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    ensure_belongs_to(&schedule, &service)?;
    user.authorize(SchedulePolicy::update, &schedule).await?;
    actions::schedules::set_enabled(&user, &mut schedule, form.enabled).await?;

    let status = if form.enabled {
        "Schedule enabled."
    } else {
        "Schedule paused."
    };
    Ok(redirect!(service_handlers::show, &service).with("status", status))
}

pub async fn run_schedule(
    Authenticated(user): Authenticated<User>,
    service: Service,
    schedule: Schedule,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    ensure_belongs_to(&schedule, &service)?;
    user.authorize(SchedulePolicy::update, &schedule).await?;

    actions::schedules::queue_run(schedule.id).await?;

    Ok(redirect!(service_handlers::show, &service).with("status", "Cron job queued."))
}

pub async fn destroy_schedule(
    Authenticated(user): Authenticated<User>,
    service: Service,
    schedule: Schedule,
) -> laravel::Result<Redirect> {
    let service = load_service_for_update(&user, service.id).await?;
    ensure_belongs_to(&schedule, &service)?;
    user.authorize(SchedulePolicy::delete, &schedule).await?;
    let name = schedule.name.clone();
    let logs = actions::log_cleanup::schedule_runs(vec![schedule.id]).await?;
    schedule.delete().await?;
    actions::log_cleanup::remove(logs).await;

    AuditRecorded::emit(&user, "schedule.deleted", "deployments", "schedule", Some(&name), None).await;

    Ok(redirect!(service_handlers::show, &service).with("status", "Cron job deleted."))
}

/// Part of the last run's output.
pub async fn backup_log(
    Authenticated(user): Authenticated<User>,
    backup: ServiceBackup,
    Query(q): Query<LogChunkQuery>,
) -> laravel::Result<Json<LogChunk>> {
    let backup = ServiceBackup::find_or_fail(backup.id).await?;
    let service = Service::query()
        .with(Service::project)
        .find_or_fail(backup.service_id)
        .await?;
    user.authorize(ServicePolicy::view, &service).await?;

    Ok(Json(log_files::chunk(backup.log_path.as_deref(), q.at()).await))
}
