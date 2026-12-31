//! What a package operation may do on a host, decided against what the host says right now.

use agent_proto::message::StreamKind;
use std::collections::HashSet;
use std::time::Duration;

use agent_proto::rpc::SearchPackagesRequest;
use host_tasks::{PackageChange, check_removal, installed_on};
use os::OsCli;
use os::exec::CommandExecutor;
use os::package::{PackageCandidate, PackageManager, PackageName, PackageQuery, detect_search_manager};

pub use host_tasks::package_support as support;
use serde::{Deserialize, Serialize};

use crate::models::{PackageOperation, Server};
use crate::services::server;
use crate::services::server::executor::ServerExecutor;
use crate::services::server::inspection::{Inspected, failure};

const MAX_LISTED: usize = 300;
pub const MAX_SELECTED: usize = 100;
const SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Removal {
    pub name: String,
    /// Everything that would go, the named package included.
    pub removes: Vec<String>,
    /// Why it is refused; absent when it may go ahead.
    pub refusal: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub protected: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct InstalledList {
    pub packages: Vec<Installed>,
    /// How many matched, which can be more than were sent.
    pub total: usize,
}

pub async fn executor(server: &Server) -> Result<CommandExecutor, String> {
    ServerExecutor::new(server)?.script_executor().await
}

/// Packages the host's index offers by a name like `query`; nothing is stored. A host that cannot
/// answer the typed call is asked through the builders, never through the mailbox.
pub async fn matches(server: &Server, query: PackageQuery) -> Result<Vec<PackageCandidate>, String> {
    let search = async {
        let host = ServerExecutor::new(server)?;
        let request = SearchPackagesRequest {
            query: query.as_str().to_string(),
        };
        match host
            .typed(StreamKind::SearchPackages, async |client| {
                client.search_packages(request).await
            })
            .await
        {
            Some(reply) => reply
                .map(|list| list.packages)
                .map_err(|status| status.message().to_string()),
            None => {
                let executor = host.direct_script_executor().await?;
                let manager = detect_search_manager(&executor)
                    .await
                    .ok_or("This host's packages cannot be searched.")?;
                OsCli::new(&executor)
                    .package_api()
                    .matches(manager, query)
                    .run()
                    .await
                    .map_err(|error| failure(&error))
            }
        }
    };
    tokio::time::timeout(SEARCH_TIMEOUT, search)
        .await
        .map_err(|_| "The package search took too long.".to_string())?
}

/// Every package on the host; [`search`] narrows it.
pub async fn installed(server: &Server) -> Inspected<Vec<Installed>> {
    let listed = async {
        let executor = executor(server).await?;
        let manager = support(&executor).await?;
        installed_on(&executor, manager).await
    };
    let mut packages = match listed.await {
        Ok(packages) => packages,
        Err(reason) => return Inspected::Unavailable { reason },
    };
    packages.sort_by(|a, b| (&a.name, &a.arch).cmp(&(&b.name, &b.arch)));
    let report = packages
        .into_iter()
        .map(|package| Installed {
            protected: server::protected_packages::protection(&package.name).is_some(),
            name: package.name,
            version: package.version,
            arch: package.arch,
        })
        .collect();
    Inspected::Ready { report }
}

pub fn search(mut packages: Vec<Installed>, query: &str) -> InstalledList {
    let query = query.trim().to_ascii_lowercase();
    packages.retain(|package| package.name.to_ascii_lowercase().contains(&query));
    let total = packages.len();
    packages.truncate(MAX_LISTED);
    InstalledList { packages, total }
}

/// Those of the comma-separated `names` that are installed, however long the whole list is.
pub fn named(mut packages: Vec<Installed>, names: &str) -> InstalledList {
    let names: HashSet<&str> = names.split(',').collect();
    packages.retain(|package| names.contains(package.name.as_str()));
    let total = packages.len();
    packages.truncate(MAX_LISTED);
    InstalledList { packages, total }
}

fn protected_refusal(name: &str) -> Option<String> {
    server::protected_packages::protection(name)
        .map(|group| format!("{name} is protected: it is part of {}.", group.label()))
}

/// Looks at what removing `name` would take, and refuses if any of it is protected.
pub async fn preview_removal(
    executor: &CommandExecutor,
    manager: PackageManager,
    name: &PackageName,
) -> Result<Removal, String> {
    let check = check_removal(executor, manager, name, &protected_refusal).await?;
    Ok(Removal {
        name: name.as_str().to_string(),
        removes: check.removes,
        refusal: check.refusal,
    })
}

impl From<PackageOperation> for PackageChange {
    fn from(operation: PackageOperation) -> Self {
        match operation {
            PackageOperation::Refresh => Self::Refresh,
            PackageOperation::UpgradeAll => Self::UpgradeAll,
            PackageOperation::UpgradeSecurity => Self::UpgradeSecurity,
            PackageOperation::UpgradeSelected => Self::UpgradeSelected,
            PackageOperation::Install => Self::Install,
            PackageOperation::Remove => Self::Remove,
        }
    }
}
