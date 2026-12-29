use std::collections::BTreeMap;

use serde_yaml_ng::{Mapping, Value as Yaml};
use sha2::{Digest, Sha256};

/// The images `docker stack deploy` needs for services it cannot build itself.
#[derive(Debug, PartialEq, Eq)]
pub struct StackBuild {
    /// A compose file naming the image of every built service, merged over the user's.
    pub yaml: String,
    /// The services to build, each with the image it becomes.
    pub images: Vec<(String, String)>,
}

/// `None` when no service declares `build:`. `repo` is where the images go and `release` tags them,
/// so every deployment rolls out its own.
pub fn stack_build(compose: &str, repo: &str, release: u64) -> Result<Option<StackBuild>, String> {
    let unreadable = |error: serde_yaml_ng::Error| format!("The compose file could not be read: {error}");
    if compose.trim().is_empty() {
        return Ok(None);
    }
    let mut document: Yaml = serde_yaml_ng::from_str(compose).map_err(unreadable)?;
    document.apply_merge().map_err(unreadable)?;
    let Some(services) = document.get("services").and_then(Yaml::as_mapping) else {
        return Ok(None);
    };
    let built = |service: &Yaml| service.get("build").is_some_and(|build| !build.is_null());

    let slug = |name: &str| {
        name.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-")
    };
    let mut slugs = BTreeMap::<String, usize>::new();
    for (name, service) in services {
        if let Some(name) = name.as_str().filter(|_| built(service)) {
            *slugs.entry(slug(name)).or_default() += 1;
        }
    }

    let mut images = Vec::new();
    // Other services may run an image one service builds, by the name the file gave it.
    let mut renamed = BTreeMap::new();
    for (name, service) in services {
        let Some(name) = name.as_str().filter(|_| built(service)) else {
            continue;
        };
        let mut slug = slug(name);
        // `my_app` and `my-app` would otherwise build over each other's image.
        if slugs.get(&slug).is_some_and(|count| *count > 1) && slug != name {
            let short = hex::encode(&Sha256::digest(name.as_bytes())[..4]);
            slug = format!("{slug}-{short}");
        }
        let image = format!("{repo}-{slug}:{release}");
        if let Some(declared) = service.get("image").and_then(Yaml::as_str) {
            renamed.insert(declared, image.clone());
        }
        images.push((name.to_string(), image));
    }
    if images.is_empty() {
        return Ok(None);
    }

    let mut overrides = Mapping::new();
    let named = |image: &str| Yaml::Mapping(Mapping::from_iter([("image".into(), image.into())]));
    for (name, image) in &images {
        overrides.insert(name.as_str().into(), named(image));
    }
    for (name, service) in services {
        let declared = service.get("image").and_then(Yaml::as_str);
        if !built(service)
            && let Some(image) = declared.and_then(|declared| renamed.get(declared))
        {
            overrides.insert(name.clone(), named(image));
        }
    }
    let mut file = Mapping::new();
    // `stack deploy` refuses to merge files that name different versions.
    if let Some(version) = document.get("version") {
        file.insert("version".into(), version.clone());
    }
    file.insert("services".into(), Yaml::Mapping(overrides));
    let yaml = serde_yaml_ng::to_string(&file).map_err(unreadable)?;
    Ok(Some(StackBuild { yaml, images }))
}
