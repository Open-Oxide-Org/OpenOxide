//! The package suggestions endpoint: who may ask, and what may be asked.

#[path = "support/package_host.rs"]
#[allow(dead_code)]
mod package_host;

use app::services::server::packages::{Installed, named};
use laravel::testing::prelude::*;
use package_host::shared_server;

#[laravel::test]
async fn only_admins_may_search_and_only_for_package_names(app: Application) -> laravel::Result<()> {
    let (owner, member, server) = shared_server().await?;
    let url = format!("/servers/{}/packages/search", server.id);

    app.get(format!("{url}?q=htop"))
        .acting_as(&member)
        .await
        .assert_forbidden();
    for bad in ["", "?q=h", "?q=--installed", "?q=a%3Bb"] {
        app.get(format!("{url}{bad}"))
            .acting_as(&owner)
            .await
            .assert_status(422);
    }
    Ok(())
}

#[laravel::test]
async fn a_host_that_cannot_be_reached_says_so_without_queueing_a_command(app: Application) -> laravel::Result<()> {
    let (owner, _, server) = shared_server().await?;

    let response = app
        .get(format!("/servers/{}/packages/search?q=htop", server.id))
        .acting_as(&owner)
        .await;
    response.assert_ok();
    assert_eq!(response.json()["state"], "unavailable");
    assert!(app::models::AgentCommand::query().first().await?.is_none());
    Ok(())
}

#[test]
fn installed_packages_are_found_by_exact_name_only() {
    let installed = |name: &str| Installed {
        name: name.into(),
        version: "1".into(),
        arch: "amd64".into(),
        protected: false,
    };
    let list = named(
        vec![installed("git"), installed("git-man"), installed("wget")],
        "git,wget,htop",
    );

    let names: Vec<&str> = list.packages.iter().map(|package| package.name.as_str()).collect();
    assert_eq!(names, ["git", "wget"]);
}
