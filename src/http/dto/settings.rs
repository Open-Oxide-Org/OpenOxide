use laravel::hash::Password;

use crate::models::{Service, ServiceKind, User};

#[laravel::input]
#[validate(authenticated)]
pub struct UpdateProfile {
    #[validate(required, max_length(120))]
    pub name: String,
    #[transform(lowercase)]
    #[validate(required, email, max_length(200), unique(User::email, ignore = user))]
    pub email: String,
    pub avatar: Option<String>,
}

/// What the audit log needs of a service to draw its icon.
#[derive(serde::Serialize)]
pub struct AuditedService {
    pub name: String,
    pub kind: ServiceKind,
    pub db_kind: Option<String>,
    pub image: Option<String>,
    pub repo_url: Option<String>,
    pub runtime: Option<String>,
    pub template_id: Option<String>,
    pub template_logo: Option<String>,
    pub compose_yaml: Option<String>,
}

impl From<Service> for AuditedService {
    fn from(service: Service) -> Self {
        Self {
            name: service.name,
            kind: service.kind,
            db_kind: service.db_kind,
            image: service.image,
            repo_url: service.repo_url,
            runtime: service.runtime,
            template_id: service.template_id,
            template_logo: service.template_logo,
            compose_yaml: service.compose_yaml,
        }
    }
}

#[laravel::query]
pub struct AvatarQuery {
    pub v: Option<String>,
}

#[laravel::input]
#[validate(authenticated)]
pub struct UpdatePassword {
    #[validate(required, current_password)]
    pub current_password: Password,
    #[validate(required, min_length(8), confirmed)]
    pub password: Password,
}
