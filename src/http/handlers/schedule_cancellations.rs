use laravel::prelude::*;

use crate::actions;
use crate::events::AuditRecorded;
use crate::models::{Schedule, SchedulePolicy, User};

pub async fn store(Authenticated(user): Authenticated<User>, schedule: Schedule) -> laravel::Result<Redirect> {
    user.authorize(SchedulePolicy::update, &schedule).await?;

    actions::schedules::cancel_run(schedule.id).await?;

    AuditRecorded::on(&user, "schedule.cancelled", &schedule).await;

    Ok(Redirect::back().with("status", "Schedule run cancelled."))
}
