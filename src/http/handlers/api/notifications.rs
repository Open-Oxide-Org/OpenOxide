use laravel::auth::Authenticated;
use laravel::http::{Json, Query};

use crate::http::dto::api::notifications::NotificationList;
use crate::http::dto::pagination::{PageQuery, ResultList};
use crate::models::{InAppNotification, User, Workspace};

pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(q): Query<PageQuery>,
) -> laravel::Result<Json<NotificationList>> {
    let workspace = Workspace::active(&user).await?.id();
    let mine = InAppNotification::user_id.eq(user.id) & InAppNotification::workspace_id.eq(Some(workspace));
    let unread_count = InAppNotification::query()
        .filter(mine.clone() & InAppNotification::read_at.is_null())
        .count()
        .await?;
    let page = InAppNotification::query()
        .filter(mine)
        .order_by(InAppNotification::id.desc())
        .cursor_paginate(q.page_size())
        .cursor(q.page_token.as_deref())
        .await?;
    let list = ResultList::from_page(page);

    Ok(Json(NotificationList {
        unread_count,
        results: list.results,
        next_page_token: list.next_page_token,
    }))
}
