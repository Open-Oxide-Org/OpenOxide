//! Images: an application's source built into one, pulled, and pushed on.

use crate::services::deploy::checkout::{Checkout, SeenBlobs};
use crate::services::deploy::image::{build, pull, push};
use agent_proto_macros::host_service;
use std::fmt;

use builder::Build;

use crate::prelude::*;

#[host_service]
impl Deploy {
    /// Fetches or unpacks an application's source and builds its image.
    #[task(BuildApplication)]
    async fn build_application(
        source: AppSource,
        recipe: BuildRecipe,
        builder: String,
        notes: Vec<String>,
    ) -> Result<SeenBlobs, String> {
        build(&ctx::executor(), &source, &recipe, &builder, &notes).await
    }

    #[task(PullImage)]
    async fn pull_image(image: String) -> Result<(), String> {
        pull(&ctx::docker(), &image).await
    }

    /// Reports the digest the registry gave the image.
    #[task(PushImage)]
    async fn push_image(local: String, target: String) -> Result<String, String> {
        push(&ctx::docker(), &local, &target).await
    }
}

/// What to build. Its variables hold the service's secrets.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BuildRecipe(pub Build);

impl fmt::Debug for BuildRecipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BuildRecipe")
            .field("image", &self.0.image)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum AppSource {
    Git {
        checkout: Checkout,
    },
    /// An archive already uploaded beside `dir`, which it replaces.
    Archive {
        dir: String,
        archive: String,
    },
}
