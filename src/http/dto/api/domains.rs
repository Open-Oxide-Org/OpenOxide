use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::http::dto::services::{Hostname, SaveServiceDomain};
use crate::models::{CertificateType, ServiceDomain};

#[laravel::input]
#[validate(authenticated)]
pub struct PatchDomain {
    #[validate(required, max_length(255), Hostname)]
    pub host: Sometimes<String>,
    pub path: Sometimes<String>,
    pub port: Sometimes<i32>,
    pub https: Sometimes<bool>,
    pub certificate_type: Sometimes<CertificateType>,
    pub strip_path: Sometimes<bool>,
    pub internal_path: Sometimes<Option<String>>,
    pub custom_cert_resolver: Sometimes<Option<String>>,
    pub custom_entrypoint: Sometimes<Option<String>>,
    pub middlewares: Sometimes<Vec<String>>,
    pub service_name: Sometimes<Option<String>>,
    pub dns_zone_id: Option<u64>,
}

impl PatchDomain {
    /// The whole definition after this patch: what it leaves out keeps the stored value.
    pub fn onto(self, domain: &ServiceDomain) -> SaveServiceDomain {
        macro_rules! or_stored {
            ($field:ident) => {
                self.$field
                    .present()
                    .cloned()
                    .unwrap_or_else(|| domain.$field.clone())
            };
        }
        SaveServiceDomain {
            host: or_stored!(host),
            path: or_stored!(path),
            port: or_stored!(port),
            https: or_stored!(https),
            certificate_type: or_stored!(certificate_type),
            strip_path: or_stored!(strip_path),
            internal_path: or_stored!(internal_path),
            custom_cert_resolver: or_stored!(custom_cert_resolver),
            custom_entrypoint: or_stored!(custom_entrypoint),
            middlewares: self
                .middlewares
                .present()
                .cloned()
                .unwrap_or_else(|| references(domain.middlewares.as_deref())),
            service_name: or_stored!(service_name),
            dns_zone_id: self.dns_zone_id,
        }
    }
}

fn references(middlewares: Option<&str>) -> Vec<String> {
    middlewares
        .into_iter()
        .flat_map(|list| list.split(','))
        .map(str::to_string)
        .collect()
}

#[derive(Serialize)]
pub struct DomainResource {
    pub id: u64,
    pub service_id: u64,
    pub host: String,
    pub path: String,
    pub port: i32,
    pub https: bool,
    pub certificate_type: CertificateType,
    pub strip_path: bool,
    pub internal_path: Option<String>,
    pub custom_cert_resolver: Option<String>,
    pub custom_entrypoint: Option<String>,
    pub middlewares: Vec<String>,
    pub service_name: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// What happened to the host's DNS record, on a write that picked a zone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_note: Option<String>,
}

impl From<ServiceDomain> for DomainResource {
    fn from(domain: ServiceDomain) -> Self {
        Self {
            id: domain.id,
            service_id: domain.service_id,
            middlewares: references(domain.middlewares.as_deref()),
            host: domain.host,
            path: domain.path,
            port: domain.port,
            https: domain.https,
            certificate_type: domain.certificate_type,
            strip_path: domain.strip_path,
            internal_path: domain.internal_path,
            custom_cert_resolver: domain.custom_cert_resolver,
            custom_entrypoint: domain.custom_entrypoint,
            service_name: domain.service_name,
            created_at: domain.created_at,
            updated_at: domain.updated_at,
            dns_note: None,
        }
    }
}
