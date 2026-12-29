use std::collections::BTreeMap;

use app::actions::services::DeleteMode;
use app::actions::{environments, projects, variables};
use app::http::dto::environments::SaveEnvironment;
use app::http::dto::errors::ApiError;
use app::http::dto::projects::SaveProject;
use app::models::{AuditLog, Environment, Project, Service, ServiceKind, Tag, User, Workspace};
use app::services::deploy::EnvFile;
use laravel::model::create;
use laravel::testing::prelude::*;

fn form(name: &str, tag_names: &[&str], tag_ids: Vec<u64>) -> SaveProject {
    SaveProject {
        name: name.to_string(),
        description: None,
        tag_ids,
        tag_names: tag_names.iter().map(|name| name.to_string()).collect(),
    }
}

fn changes(pairs: &[(&str, Option<&str>)]) -> BTreeMap<String, Option<String>> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.map(str::to_string)))
        .collect()
}

async fn audited(action: &str) -> laravel::Result<u64> {
    AuditLog::query().filter(AuditLog::action.eq(action)).count().await
}

#[laravel::test]
async fn create_returns_the_production_environment_and_audits_once(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let workspace = Workspace::active(&user).await?;

    let created = projects::create(&user, &workspace, &form("shop", &[], vec![])).await?;

    let environment = Environment::find_or_fail(created.default_environment_id).await?;
    assert_eq!(environment.project_id, created.project.id);
    assert_eq!(environment.name, "production");
    assert_eq!(audited("project.created").await?, 1);

    let staging = SaveEnvironment {
        name: "staging".to_string(),
        description: None,
    };
    environments::create(&user, &created.project, &staging).await?;
    assert!(environments::create(&user, &created.project, &staging).await.is_err());
    assert_eq!(audited("environment.created").await?, 1);

    Ok(())
}

#[laravel::test]
async fn tags_are_looked_up_and_created_in_the_active_workspace(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let personal = Workspace::active(&user).await?;
    let first = projects::create(&user, &personal, &form("one", &["api", "API"], vec![])).await?;
    let personal_tag = first.project.tags().get().await?.remove(0);

    let team = Workspace::open(&user, "Team", false).await?;
    team.switch_to(&user).await?;
    let user = User::find_or_fail(user.id).await?;
    let team = Workspace::active(&user).await?;
    let second = projects::create(&user, &team, &form("two", &["api"], vec![personal_tag.id])).await?;

    let tags = second.project.tags().get().await?;
    assert_eq!(tags.len(), 1);
    assert_ne!(tags[0].id, personal_tag.id);
    assert_eq!(tags[0].workspace_id, Some(team.id()));
    assert_eq!(Tag::query().count().await?, 2);

    Ok(())
}

#[laravel::test]
async fn a_project_with_services_is_only_deleted_with_cascade(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let workspace = Workspace::active(&user).await?;
    let created = projects::create(&user, &workspace, &form("shop", &[], vec![])).await?;
    let id = created.project.id;
    create!(Service {
        project_id: id,
        environment_id: Some(created.default_environment_id),
        name: "web",
        kind: ServiceKind::App,
    })
    .await?;

    let error = projects::delete(&user, created.project, false, DeleteMode::HostCleanup)
        .await
        .unwrap_err();
    assert_eq!(
        error.downcast_ref::<ApiError>().map(|error| error.code),
        Some("project_not_empty")
    );
    assert_eq!(audited("project.deleted").await?, 0);

    let project = Project::find_or_fail(id).await?;
    assert!(
        projects::delete(&user, project, true, DeleteMode::HostCleanup)
            .await?
            .is_ok()
    );
    assert!(Project::find(id).await?.is_none());
    assert_eq!(audited("project.deleted").await?, 1);

    Ok(())
}

#[laravel::test]
async fn concurrent_variable_patches_keep_every_key(_app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let workspace = Workspace::active(&user).await?;
    let id = projects::create(&user, &workspace, &form("shop", &[], vec![]))
        .await?
        .default_environment_id;
    variables::replace(&user, id, Some("# shared\nOLD=1\nKEEP='a b'\n")).await?;

    let first = changes(&[("FIRST", Some("one"))]);
    let second = changes(&[("SECOND", Some("two words")), ("OLD", None)]);
    let (a, b) = tokio::join!(
        variables::patch(&user, id, &first),
        variables::patch(&user, id, &second),
    );
    a?;
    b?;

    let text = variables::read(&Environment::find_or_fail(id).await?);
    let pairs = EnvFile::parse(&text).pairs();
    assert_eq!(pairs.len(), 3);
    assert_eq!(pairs["FIRST"], "one");
    assert_eq!(pairs["SECOND"], "two words");
    assert_eq!(pairs["KEEP"], "a b");
    assert!(text.starts_with("# shared\n"));
    assert_eq!(audited("environment.variables_updated").await?, 3);

    variables::patch(&user, id, &first).await?;
    assert_eq!(audited("environment.variables_updated").await?, 3);

    Ok(())
}

#[test]
fn an_edit_reads_back_exactly_and_replaces_multiline_values() {
    let text = "export A=1\nPEM=\"line\nB=not-a-variable\"\nA=2\n";
    let value = "q\"uo\\te\n#$x\t ";

    let edited = EnvFile::edit(text, &changes(&[("PEM", Some(value)), ("A", Some("3"))])).unwrap();

    let pairs = EnvFile::parse(&edited).pairs();
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs["PEM"], value);
    assert_eq!(pairs["A"], "3");
}

#[test]
fn an_edit_refuses_bad_names_and_unclosed_values() {
    assert!(EnvFile::edit("", &changes(&[("A=B", Some("1"))])).is_err());
    assert!(EnvFile::edit("A=\"open\n", &changes(&[("B", Some("1"))])).is_err());
}
