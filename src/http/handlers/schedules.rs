use axum::Extension;
use laravel::auth::Authenticated;
use laravel::http::{Json, StatusCode};
use laravel::inertia::{self, Page, props};
use laravel::model::update;
use laravel::prelude::*;

use crate::actions;
use crate::events::{AuditRecorded, AuditResource};
use crate::http::dto::errors::ApiError;
use crate::http::dto::schedules::{SaveSchedule, ScheduleRun, ScheduleServerOption, SetEnabled, UpdateSchedule};
use crate::http::guards::ApiAccess;
use crate::models::{
    AuditChange, Schedule, SchedulePolicy, ScheduleScope, Server, ServerPolicy, TokenScope, User, Workspace,
};
use crate::services::log_files;

/// Script schedules of the panel host and of the user's servers; service schedules live on their
/// service.
pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let host = actions::schedules::panel_server(&user).await?;
    let servers = Server::query()
        .filter(crate::workspace_servers!(scope))
        .order_by(Server::name.asc())
        .get()
        .await?;
    let schedules = Schedule::query()
        .filter(
            crate::in_workspace!(Schedule, scope)
                & Schedule::scope.is_in([ScheduleScope::Panel, ScheduleScope::Server]),
        )
        .order_by(Schedule::id.desc())
        .get()
        .await?;
    let servers: Vec<ScheduleServerOption> = servers
        .into_iter()
        .map(|s| ScheduleServerOption {
            id: s.id,
            name: s.name,
            host: s.host,
            os_info: s.os_info,
            is_local: s.id == host.id,
        })
        .collect();

    Ok(inertia::render(
        "Schedules",
        props! {
            schedules => log_files::embed_each(&schedules, "last_output", |s| s.log_path.as_deref()).await,
            servers => servers,
        },
    ))
}

/// One script schedule with its run history.
pub async fn show(Authenticated(user): Authenticated<User>, schedule: Schedule) -> laravel::Result<Page> {
    user.authorize(SchedulePolicy::view, &schedule).await?;
    ensure_script_scope(&schedule)?;

    let target = match (schedule.scope, schedule.server_id) {
        (ScheduleScope::Server, Some(id)) => Server::find_or_fail(id).await?.name,
        _ => "localhost".to_string(),
    };

    Ok(inertia::render(
        "ScheduleShow",
        props! {
            schedule => log_files::embed(&schedule, "last_output", schedule.log_path.as_deref()).await,
            target => target,
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<SaveSchedule>,
) -> laravel::Result<Redirect> {
    let (scope, server) = actions::schedules::script_target(&user, form.server_id).await?;
    user.authorize(ServerPolicy::administer, &server).await?;
    actions::schedules::create_script(&user, scope, &server, &form).await?;

    Ok(redirect!(index).with("status", "Schedule created."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut schedule: Schedule,
    Valid(form): Valid<UpdateSchedule>,
) -> laravel::Result<Redirect> {
    user.authorize(SchedulePolicy::update, &schedule).await?;
    ensure_script_scope(&schedule)?;

    let name = form.name.present().cloned().unwrap_or_else(|| schedule.name.clone());
    let cron_expression = form
        .cron_expression
        .present()
        .cloned()
        .unwrap_or_else(|| schedule.cron_expression.clone());
    let script = form.script.present().cloned().or_else(|| schedule.script.clone());
    let description = form
        .description
        .present()
        .cloned()
        .unwrap_or_else(|| schedule.description.clone());
    let timezone = form
        .timezone
        .present()
        .cloned()
        .unwrap_or_else(|| schedule.timezone.clone());
    let enabled = form.enabled.present().copied().unwrap_or(schedule.enabled);
    let (scope, server_id) = match form.server_id.present() {
        Some(requested) => {
            let (scope, server) = actions::schedules::script_target(&user, *requested).await?;
            user.authorize(ServerPolicy::administer, &server).await?;
            (scope, Some(server.id))
        }
        None => (schedule.scope, schedule.server_id),
    };

    let before = schedule.clone();
    update!(schedule {
        scope: scope,
        server_id: server_id,
        name: &name,
        cron_expression: &cron_expression,
        description: description,
        timezone: timezone,
        script: script,
        enabled: enabled,
    })
    .await?;

    AuditRecorded::on(&user, "schedule.updated", &schedule)
        .changes(AuditChange::between(&before, &schedule).await)
        .await;

    Ok(landing(&schedule).with("status", "Schedule updated."))
}

pub async fn update_enabled(
    Authenticated(user): Authenticated<User>,
    mut schedule: Schedule,
    Valid(form): Valid<SetEnabled>,
) -> laravel::Result<Redirect> {
    user.authorize(SchedulePolicy::update, &schedule).await?;

    actions::schedules::set_enabled(&user, &mut schedule, form.enabled).await?;

    let status = if form.enabled {
        "Schedule enabled."
    } else {
        "Schedule paused."
    };
    Ok(landing(&schedule).with("status", status))
}

pub async fn run_now(Authenticated(user): Authenticated<User>, schedule: Schedule) -> laravel::Result<Redirect> {
    user.authorize(SchedulePolicy::update, &schedule).await?;

    actions::schedules::queue_run(schedule.id).await?;

    Ok(landing(&schedule).with("status", "Schedule run queued."))
}

/// Service schedules are managed from their service.
fn ensure_script_scope(schedule: &Schedule) -> laravel::Result<()> {
    if schedule.scope == ScheduleScope::Service {
        return Err(ApiError::not_found());
    }
    Ok(())
}

/// Panel schedules return to the global page; server schedules to wherever they were edited.
fn landing(schedule: &Schedule) -> Redirect {
    match schedule.scope {
        ScheduleScope::Panel => redirect!(index),
        ScheduleScope::Service | ScheduleScope::Server => Redirect::back(),
    }
}

async fn find_owned(user: &User, id: u64) -> laravel::Result<Schedule> {
    let scope = Workspace::active(user).await?.scope();
    Schedule::query()
        .filter(Schedule::id.eq(id) & crate::in_workspace!(Schedule, scope))
        .first()
        .await?
        .ok_or_else(ApiError::not_found)
}

pub async fn api_get(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<Json<ScheduleRun>> {
    Ok(Json(visible(find_owned(&user, id).await?, &access).await))
}

pub async fn api_run(
    Authenticated(user): Authenticated<User>,
    Extension(access): Extension<ApiAccess>,
    Params(id): Params<u64>,
) -> laravel::Result<(StatusCode, Json<ScheduleRun>)> {
    let schedule = find_owned(&user, id).await?;
    user.authorize(SchedulePolicy::update, &schedule).await?;

    actions::schedules::queue_run(schedule.id).await?;

    Ok((
        StatusCode::ACCEPTED,
        Json(visible(find_owned(&user, id).await?, &access).await),
    ))
}

/// The run as this token may see it: the output is a log.
async fn visible(schedule: Schedule, access: &ApiAccess) -> ScheduleRun {
    let mut run = ScheduleRun::from(&schedule);
    if access.allows(TokenScope::Logs) {
        run.output = Some(schedule.last_output().await).filter(|output| !output.is_empty());
    }
    run
}

pub async fn destroy(Authenticated(user): Authenticated<User>, schedule: Schedule) -> laravel::Result<Redirect> {
    user.authorize(SchedulePolicy::delete, &schedule).await?;
    let name = schedule.name.clone();
    let redirect = landing(&schedule);
    let logs = actions::log_cleanup::schedule_runs(vec![schedule.id]).await?;
    schedule.delete().await?;
    actions::log_cleanup::remove(logs).await;

    AuditRecorded::on(&user, "schedule.deleted", (AuditResource::Schedule, &name)).await;

    Ok(redirect.with("status", "Schedule deleted."))
}
