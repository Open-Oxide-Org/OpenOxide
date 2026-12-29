use os::package::PackageName;
use serde_json::json;

use crate::http::dto::errors::ApiError;
use crate::models::PackageOperation;
use crate::services::server::packages::MAX_SELECTED;

#[laravel::input]
#[validate(authenticated)]
pub struct StorePackageRun {
    pub operation: PackageOperation,
    #[serde(default)]
    pub packages: Vec<String>,
}

impl StorePackageRun {
    /// The named packages, when their number and spelling suit the operation.
    pub fn names(&self) -> laravel::Result<Vec<PackageName>> {
        let invalid = |message: &str| ApiError::fields(message, json!({ "packages": [message] }));
        let allowed = match self.operation {
            PackageOperation::Refresh | PackageOperation::UpgradeSecurity | PackageOperation::UpgradeAll => 0..=0,
            PackageOperation::UpgradeSelected => 1..=MAX_SELECTED,
            PackageOperation::Install | PackageOperation::Remove => 1..=1,
        };
        if !allowed.contains(&self.packages.len()) {
            return Err(invalid("Name the right number of packages for this operation."));
        }
        self.packages
            .iter()
            .map(|name| PackageName::parse(name).ok_or_else(|| invalid("That is not a package name.")))
            .collect()
    }
}

#[laravel::input]
#[validate(authenticated)]
pub struct RebootServer {
    /// The server's name, typed again.
    pub confirm: String,
}

#[laravel::query]
pub struct FindPackages {
    pub q: Option<String>,
}

#[laravel::query]
pub struct SearchPackages {
    pub query: Option<String>,
    /// Comma-separated exact names, to ask which of them are installed.
    pub names: Option<String>,
    pub refresh: Option<u8>,
}

#[laravel::query]
pub struct StreamFrom {
    pub offset: Option<u64>,
}
