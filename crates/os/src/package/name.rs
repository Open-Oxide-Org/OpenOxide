/// A package name safe to hand to a package manager: never an option, a path, a group or a glob.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PackageName(String);

const MAX_NAME: usize = 128;

impl PackageName {
    /// Accepts `name` or `name:arch`. A trailing `-` is refused because apt reads it as "remove".
    pub fn parse(text: &str) -> Option<Self> {
        let (name, arch) = match text.split_once(':') {
            Some((name, arch)) => (name, Some(arch)),
            None => (text, None),
        };
        let starts_well = name.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let chars_ok = name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
        let arch_ok =
            arch.is_none_or(|arch| !arch.is_empty() && arch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        (text.len() <= MAX_NAME && starts_well && chars_ok && arch_ok && !name.ends_with('-'))
            .then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The name without its `:arch` suffix.
    pub fn base(&self) -> &str {
        self.0.split_once(':').map_or(&self.0, |(name, _)| name)
    }
}
