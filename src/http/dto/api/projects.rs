use laravel::time::Timestamp;
use laravel::validation::Sometimes;
use serde::Serialize;

use crate::models::{Project, Tag};

#[laravel::input]
#[validate(authenticated)]
pub struct PatchProject {
    #[validate(required, max_length(120))]
    pub name: Sometimes<String>,
    #[validate(max_length(1000))]
    pub description: Sometimes<Option<String>>,
    /// Sending either tag list replaces the project's tags.
    pub tag_ids: Sometimes<Vec<u64>>,
    pub tag_names: Sometimes<Vec<String>>,
}

#[laravel::query]
pub struct DeleteProjectQuery {
    pub cascade: Option<bool>,
    /// Delete the records of services whose server cannot be reached to clean them up.
    pub force: Option<bool>,
}

#[derive(Serialize)]
pub struct ProjectResource {
    pub id: u64,
    pub name: String,
    pub slug: String,
    pub description: Option<String>,
    pub tags: Vec<TagResource>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

#[derive(Serialize)]
pub struct TagResource {
    pub id: u64,
    pub name: String,
    pub color: String,
}

#[derive(Serialize)]
pub struct CreatedProjectResource {
    #[serde(flatten)]
    pub project: ProjectResource,
    pub default_environment_id: u64,
}

impl ProjectResource {
    pub fn new(project: Project, tags: Vec<Tag>) -> Self {
        Self {
            id: project.id,
            name: project.name,
            slug: project.slug,
            description: project.description,
            tags: tags
                .into_iter()
                .map(|tag| TagResource {
                    id: tag.id,
                    name: tag.name,
                    color: tag.color,
                })
                .collect(),
            created_at: project.created_at,
            updated_at: project.updated_at,
        }
    }
}
