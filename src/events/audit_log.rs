use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::event::Event;

use crate::http::middleware::client_ip;
use crate::models::{AuditChange, Certificate, Schedule, Server, Service, User, Workflow, Workspace};

#[derive(Event)]
pub struct AuditRecorded {
    pub user_id: u64,
    pub workspace_id: Option<u64>,
    pub user_email: String,
    pub action: String,
    pub category: String,
    pub resource_type: String,
    pub resource_name: Option<String>,
    pub ip_address: Option<String>,
    pub metadata: Option<String>,
    pub changes: Option<Vec<AuditChange>>,
}

/// What an audited action was done to; it decides the category the entry is filed under.
#[derive(Clone, Copy)]
pub enum AuditResource {
    ApiToken,
    Certificate,
    Destination,
    DnsProvider,
    DnsRecord,
    Environment,
    GitProvider,
    MailProvider,
    Network,
    NotificationChannel,
    Panel,
    PanelBackup,
    Project,
    Registry,
    Schedule,
    Server,
    Service,
    ServiceBackup,
    ServiceDomain,
    ServiceMount,
    ServicePatch,
    ServicePort,
    ServiceRedirect,
    SshKey,
    Tag,
    User,
    VaultProvider,
    Workflow,
    Workspace,
}

impl AuditResource {
    fn category(self) -> &'static str {
        match self {
            Self::ApiToken | Self::User | Self::Workspace => "access",
            Self::Certificate
            | Self::Destination
            | Self::DnsProvider
            | Self::DnsRecord
            | Self::GitProvider
            | Self::Network
            | Self::Registry
            | Self::Server
            | Self::SshKey => "infrastructure",
            Self::Environment
            | Self::Project
            | Self::Schedule
            | Self::Service
            | Self::ServiceBackup
            | Self::ServiceDomain
            | Self::ServiceMount
            | Self::ServicePatch
            | Self::ServicePort
            | Self::ServiceRedirect
            | Self::Workflow => "deployments",
            Self::MailProvider
            | Self::NotificationChannel
            | Self::Panel
            | Self::PanelBackup
            | Self::Tag
            | Self::VaultProvider => "settings",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::ApiToken => "api_token",
            Self::Certificate => "certificate",
            Self::Destination => "destination",
            Self::DnsProvider => "dns_provider",
            Self::DnsRecord => "dns_record",
            Self::Environment => "environment",
            Self::GitProvider => "git_provider",
            Self::MailProvider => "mail_provider",
            Self::Network => "network",
            Self::NotificationChannel => "notification_channel",
            Self::Panel => "panel",
            Self::PanelBackup => "panel_backup",
            Self::Project => "project",
            Self::Registry => "registry",
            Self::Schedule => "schedule",
            Self::Server => "server",
            Self::Service => "service",
            Self::ServiceBackup => "service_backup",
            Self::ServiceDomain => "service_domain",
            Self::ServiceMount => "service_mount",
            Self::ServicePatch => "service_patch",
            Self::ServicePort => "service_port",
            Self::ServiceRedirect => "service_redirect",
            Self::SshKey => "ssh_key",
            Self::Tag => "tag",
            Self::User => "user",
            Self::VaultProvider => "vault_provider",
            Self::Workflow => "workflow",
            Self::Workspace => "workspace",
        }
    }
}

/// The resource of an entry and the name it is listed under.
pub trait Auditable {
    fn audit_target(&self) -> (AuditResource, Option<&str>);
}

impl Auditable for AuditResource {
    fn audit_target(&self) -> (AuditResource, Option<&str>) {
        (*self, None)
    }
}

impl<S: AsRef<str> + ?Sized> Auditable for (AuditResource, &S) {
    fn audit_target(&self) -> (AuditResource, Option<&str>) {
        (self.0, Some(self.1.as_ref()))
    }
}

impl Auditable for (AuditResource, Option<&str>) {
    fn audit_target(&self) -> (AuditResource, Option<&str>) {
        *self
    }
}

macro_rules! auditable_by_name {
    ($($model:ident),+) => {$(
        impl Auditable for &$model {
            fn audit_target(&self) -> (AuditResource, Option<&str>) {
                (AuditResource::$model, Some(&self.name))
            }
        }
    )+};
}

auditable_by_name!(Certificate, Schedule, Server, Service, Workflow, Workspace);

impl AuditRecorded {
    /// An entry by `user` about `target`, recorded when awaited.
    pub fn on(user: &User, action: &str, target: impl Auditable) -> Self {
        let (resource, name) = target.audit_target();
        Self::new(user, action, resource.category(), resource.as_str(), name, None)
    }

    pub fn detail(self, detail: impl AsRef<str>) -> Self {
        self.maybe_detail(Some(detail.as_ref()))
    }

    pub fn maybe_detail(self, detail: Option<&str>) -> Self {
        Self {
            metadata: detail.map(str::to_string),
            ..self
        }
    }

    /// For an action that knows what it changed; see [`AuditChange::between`].
    pub fn changes(self, changes: Vec<AuditChange>) -> Self {
        Self {
            changes: Some(changes),
            ..self
        }
    }

    /// Details a change that may have failed, cut to what an entry holds.
    pub fn outcome(self, subject: impl Into<String>, error: Option<impl std::fmt::Display>) -> Self {
        let subject = subject.into();
        let detail = match error {
            Some(error) => format!("{subject} (failed: {error})"),
            None => subject,
        };
        self.detail(detail.chars().take(500).collect::<String>())
    }

    /// For a category and resource only known at run time; otherwise use [`on`](Self::on).
    pub async fn emit(
        user: &User,
        action: &str,
        category: &str,
        resource_type: &str,
        resource_name: Option<&str>,
        metadata: Option<&str>,
    ) {
        Self::new(user, action, category, resource_type, resource_name, metadata).await;
    }

    fn new(
        user: &User,
        action: &str,
        category: &str,
        resource_type: &str,
        resource_name: Option<&str>,
        metadata: Option<&str>,
    ) -> Self {
        Self {
            user_id: user.id,
            workspace_id: user.active_workspace_id,
            user_email: user.email.clone(),
            action: action.to_string(),
            category: category.to_string(),
            resource_type: resource_type.to_string(),
            resource_name: resource_name.map(str::to_string),
            ip_address: client_ip(),
            metadata: metadata.map(str::to_string),
            changes: None,
        }
    }
}

impl IntoFuture for AuditRecorded {
    type Output = ();
    type IntoFuture = Pin<Box<dyn Future<Output = ()> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let _ = self.dispatch().await;
        })
    }
}
