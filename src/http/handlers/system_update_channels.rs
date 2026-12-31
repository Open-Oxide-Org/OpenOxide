use laravel::http::{IntoResponse, Response};
use laravel::prelude::*;

use crate::events::{AuditRecorded, AuditResource};
use crate::http::handlers::system_updates;
use crate::models::User;
use crate::services::update::{self, UpdateChannel, channel, release};

#[laravel::input]
#[validate(authenticated)]
pub struct ChooseChannel {
    #[validate(required)]
    pub channel: UpdateChannel,
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    Valid(input): Valid<ChooseChannel>,
) -> laravel::Result<Response> {
    if !user.is_panel_admin().await? {
        return Err(laravel::abort(403));
    }
    if channel::feed_override().is_some() {
        return Err(laravel::abort_with(
            422,
            "OPENOXIDE_UPDATE_FEED is set, so the channel cannot be changed here.",
        ));
    }
    let store = update::store();
    if store.channel() != input.channel {
        store.set_channel(input.channel)?;
        AuditRecorded::on(&user, "panel.update_channel_changed", AuditResource::Panel)
            .detail(serde_json::json!({ "channel": input.channel }).to_string())
            .await;
    }
    let latest = release::refresh().await?;
    Ok(Json(system_updates::state(&user, latest).await?).into_response())
}
