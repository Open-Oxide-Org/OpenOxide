use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::inertia::{self, Page, props};
use laravel::model::{create, update};
use laravel::prelude::*;

use crate::events::AuditRecorded;
use crate::http::dto::connection_test::ConnectionTest;
use crate::http::dto::notifications::{
    MailProviderChoice, NotificationChannelView, StoreNotificationChannel, TestNotificationChannelInput,
    UpdateNotificationChannel,
};
use crate::models::{
    AuditChange, MailProvider, MailProviderKind, NotificationChannel, NotificationChannelPolicy, User, Workspace,
};
use crate::services::notification_providers;
use crate::services::notifications::{self, NotificationChannelConfig};

/// Keeps blank secrets from `existing` (when its provider is unchanged), then rejects an incomplete config.
fn prepare_config(
    kind: &str,
    incoming: NotificationChannelConfig,
    existing: Option<&NotificationChannel>,
) -> laravel::Result<NotificationChannelConfig> {
    let config = match existing {
        Some(channel) if channel.kind == kind => incoming.keeping_secrets_of(&channel.config_encrypted),
        _ => incoming,
    };
    if let Err((field, message)) = notification_providers::validate(kind, &config) {
        laravel::validation::invalid!(format!("config.{field}") => message);
    }

    Ok(config)
}

/// A provider from the channel's own workspace, never anyone else's.
async fn mail_provider(workspace_id: Option<u64>, id: u64) -> laravel::Result<MailProvider> {
    let provider = MailProvider::find(id)
        .await?
        .filter(|provider| workspace_id.is_some() && provider.workspace_id == workspace_id);
    let Some(provider) = provider else {
        laravel::validation::invalid!(mail_provider_id => "Choose one of this workspace's mail providers.");
    };

    Ok(provider)
}

/// What a channel saves: with a mail provider, only its recipients and events.
struct Settings {
    kind: String,
    config: NotificationChannelConfig,
    mail_provider_id: Option<u64>,
}

async fn settings(
    kind: String,
    incoming: NotificationChannelConfig,
    mail_provider_id: Option<u64>,
    workspace_id: Option<u64>,
    existing: Option<&NotificationChannel>,
) -> laravel::Result<Settings> {
    let Some(id) = mail_provider_id.filter(|_| MailProviderKind::of_channel(&kind).is_some()) else {
        let config = prepare_config(&kind, incoming, existing)?;

        return Ok(Settings {
            kind,
            config,
            mail_provider_id: None,
        });
    };
    let provider = mail_provider(workspace_id, id).await?;
    let config = NotificationChannelConfig {
        to_addresses: incoming.to_addresses,
        events: incoming.events,
        ..Default::default()
    };
    if let Err((field, message)) = notification_providers::validate_recipients(&config) {
        laravel::validation::invalid!(format!("config.{field}") => message);
    }

    Ok(Settings {
        kind: provider.transport().as_str().to_string(),
        config,
        mail_provider_id: Some(provider.id),
    })
}

fn summary(kind: &str, config: &NotificationChannelConfig, mail_provider_id: Option<u64>) -> String {
    match mail_provider_id {
        Some(_) => config.to_addresses.clone().unwrap_or_default(),
        None => notifications::build_summary(kind, config),
    }
}

async fn clear_other_defaults(default: &NotificationChannel) -> laravel::Result<()> {
    NotificationChannel::query()
        .filter(NotificationChannel::user_id.eq(default.user_id) & NotificationChannel::id.ne(default.id))
        .update()
        .is_default(false)
        .await?;

    Ok(())
}

pub async fn index(Authenticated(user): Authenticated<User>) -> laravel::Result<Page> {
    let workspace = Workspace::active(&user).await?;
    let scope = workspace.scope();
    let channels = NotificationChannel::query()
        .filter(crate::in_workspace!(NotificationChannel, scope))
        .order_by(NotificationChannel::id.desc())
        .get()
        .await?;

    let providers = MailProvider::query()
        .filter(crate::in_workspace!(MailProvider, scope))
        .order_by(MailProvider::id.desc())
        .get()
        .await?;
    let choices: Vec<MailProviderChoice> = providers.iter().map(MailProviderChoice::from).collect();

    Ok(inertia::render(
        "Notifications",
        props! {
            channels => channels
                .into_iter()
                .map(|channel| NotificationChannelView::new(channel, &providers))
                .collect::<Vec<_>>(),
            mail_providers => choices,
        },
    ))
}

pub async fn store(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<StoreNotificationChannel>,
) -> laravel::Result<Redirect> {
    let workspace = Workspace::active(&user).await?;
    let name = form.name.as_str();
    let Settings {
        kind,
        config,
        mail_provider_id,
    } = settings(
        form.kind,
        form.config,
        form.mail_provider_id,
        Some(workspace.id()),
        None,
    )
    .await?;
    let kind = kind.as_str();
    let summary = summary(kind, &config, mail_provider_id);

    let channel = create!(NotificationChannel {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        mail_provider_id: mail_provider_id,
        name: name,
        kind: kind,
        summary: &summary,
        config_encrypted: &config,
        is_default: form.is_default,
    })
    .await?;
    if form.is_default {
        clear_other_defaults(&channel).await?;
    }

    AuditRecorded::emit(
        &user,
        "notification.channel_created",
        "settings",
        "notification_channel",
        Some(name),
        Some(&format!("Created {kind} notification channel")),
    )
    .await;

    Ok(redirect!(index).with("status", "Notification channel added."))
}

pub async fn update(
    Authenticated(user): Authenticated<User>,
    mut channel: NotificationChannel,
    Valid(form): Valid<UpdateNotificationChannel>,
) -> laravel::Result<Redirect> {
    user.authorize(NotificationChannelPolicy::update, &channel).await?;

    let name = form.name.as_str();
    let Settings {
        kind,
        config: merged,
        mail_provider_id,
    } = settings(
        form.kind,
        form.config,
        form.mail_provider_id,
        channel.workspace_id,
        Some(&channel),
    )
    .await?;
    let kind = kind.as_str();
    let summary = summary(kind, &merged, mail_provider_id);

    let before = channel.clone();
    update!(channel {
        mail_provider_id: mail_provider_id,
        name: name,
        kind: kind,
        summary: &summary,
        config_encrypted: &merged,
        is_default: form.is_default,
    })
    .await?;
    if form.is_default {
        clear_other_defaults(&channel).await?;
    }

    AuditRecorded::emit_changed(
        &user,
        "notification.channel_updated",
        "settings",
        "notification_channel",
        Some(&channel.name),
        None,
        AuditChange::between(&before, &channel).await,
    )
    .await;

    Ok(redirect!(index).with("status", "Notification channel updated."))
}

pub async fn test_raw(
    Authenticated(user): Authenticated<User>,
    Valid(form): Valid<TestNotificationChannelInput>,
) -> laravel::Result<Json<ConnectionTest>> {
    let mut config = form.config;
    let mut workspace_id = None;
    if let Some(id) = form.channel_id
        && let Some(saved) = NotificationChannel::find(id).await?
    {
        user.authorize(NotificationChannelPolicy::view, &saved).await?;
        workspace_id = saved.workspace_id;
        if saved.kind == form.kind {
            config = config.keeping_secrets_of(&saved.config_encrypted);
        }
    }
    let provider_id = form
        .mail_provider_id
        .filter(|_| MailProviderKind::of_channel(&form.kind).is_some());
    let outcome = match provider_id {
        Some(id) => {
            let workspace_id = match workspace_id {
                Some(id) => id,
                None => Workspace::active(&user).await?.id(),
            };
            let provider = mail_provider(Some(workspace_id), id).await?;
            notifications::probe_mail_channel(&provider, &config).await
        }
        None => notifications::probe_channel(&form.kind, &config).await,
    };

    Ok(Json(outcome.into()))
}

pub async fn test_saved(
    Authenticated(user): Authenticated<User>,
    mut channel: NotificationChannel,
) -> laravel::Result<Json<ConnectionTest>> {
    user.authorize(NotificationChannelPolicy::update, &channel).await?;

    let outcome = notifications::probe_saved_channel(&channel).await;

    let result = ConnectionTest::from(outcome);
    update!(channel {
        last_test_status: Some(result.status()),
        last_tested_at: Some(laravel::now()),
    })
    .await?;

    Ok(Json(result))
}

pub async fn destroy(
    Authenticated(user): Authenticated<User>,
    channel: NotificationChannel,
) -> laravel::Result<Redirect> {
    user.authorize(NotificationChannelPolicy::delete, &channel).await?;
    let name = channel.name.clone();
    channel.delete().await?;

    AuditRecorded::emit(
        &user,
        "notification.channel_deleted",
        "settings",
        "notification_channel",
        Some(&name),
        None,
    )
    .await;

    Ok(redirect!(index).with("status", "Notification channel deleted."))
}
