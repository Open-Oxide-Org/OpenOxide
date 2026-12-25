use laravel::auth::Authenticated;
use laravel::http::Json;
use laravel::prelude::*;

use crate::http::dto::vault::{ReferenceProvider, ReferenceProvidersQuery};
use crate::models::{Project, ProjectPolicy, User, VaultProvider, Workspace};

/// The providers whose references both save and deploy in a project: saving checks the editor's
/// providers and a deploy reads the project owner's, so only an owner's own ones satisfy both.
pub async fn index(
    Authenticated(user): Authenticated<User>,
    Query(query): Query<ReferenceProvidersQuery>,
) -> laravel::Result<Json<Vec<ReferenceProvider>>> {
    let project = Project::query().find_or_fail(query.project).await?;
    user.authorize(ProjectPolicy::view, &project).await?;
    if project.user_id != user.id {
        return Ok(Json(Vec::new()));
    }
    let scope = Workspace::active(&user).await?.scope();
    let providers = VaultProvider::query()
        .filter(crate::in_workspace!(VaultProvider, scope) & VaultProvider::user_id.eq(user.id))
        .order_by(VaultProvider::name.asc())
        .get()
        .await?;

    Ok(Json(
        providers
            .into_iter()
            .map(|provider| ReferenceProvider {
                id: provider.id,
                name: provider.name,
                provider_type: provider.provider_type,
            })
            .collect(),
    ))
}
