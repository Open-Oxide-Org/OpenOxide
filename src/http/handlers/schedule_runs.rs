use axum::extract::Path;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::log_chunks::LogChunkQuery;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::models::{Schedule, SchedulePolicy, ScheduleRunRecord, User};
use crate::services::log_files::{self, LogChunk};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    schedule: Schedule,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<ResultList<serde_json::Value>>> {
    user.authorize(SchedulePolicy::view, &schedule).await?;

    let page = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::schedule_id.eq(schedule.id))
        .order_by(ScheduleRunRecord::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;
    let next_page_token = page.next_cursor().map(|cursor| cursor.to_string());
    let mut results = Vec::new();
    for run in page.into_items() {
        results.push(log_files::embed(&run, "output", run.log_path.as_deref()).await);
    }
    Ok(Json(ResultList {
        results,
        next_page_token,
    }))
}

/// Part of one run's output.
pub async fn show(
    Authenticated(user): Authenticated<User>,
    Path((schedule_id, run_id)): Path<(u64, u64)>,
    Query(q): Query<LogChunkQuery>,
) -> laravel::Result<Json<LogChunk>> {
    let schedule = Schedule::find_or_fail(schedule_id).await?;
    user.authorize(SchedulePolicy::view, &schedule).await?;
    let run = ScheduleRunRecord::query()
        .filter(ScheduleRunRecord::schedule_id.eq(schedule.id))
        .find_or_fail(run_id)
        .await?;

    Ok(Json(log_files::chunk(run.log_path.as_deref(), q.at()).await))
}
