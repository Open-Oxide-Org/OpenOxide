//! Type-ahead search of the package index: names and one-line summaries, best matches first.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecResult};

use super::PackageManager;

pub const MIN_QUERY: usize = 2;
pub const MAX_QUERY: usize = 64;
pub const MAX_CANDIDATES: usize = 30;

/// Part of a package name: never an option, a regex, a glob or anything a shell reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageQuery(String);

impl PackageQuery {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let fits = (MIN_QUERY..=MAX_QUERY).contains(&text.len());
        let starts_well = text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
        let chars_ok = text.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
        (fits && starts_well && chars_ok).then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// `apt-cache search` reads its argument as a regular expression.
    fn regex(&self) -> String {
        self.0.replace('.', "\\.").replace('+', "\\+")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageCandidate {
    pub name: String,
    pub summary: String,
}

/// Only apt, dnf and apk can be searched here; other managers have no command.
pub struct PackageMatchesBuilder<'a> {
    executor: &'a CommandExecutor,
    manager: PackageManager,
    query: PackageQuery,
}

impl<'a> PackageMatchesBuilder<'a> {
    pub(crate) fn new(executor: &'a CommandExecutor, manager: PackageManager, query: PackageQuery) -> Self {
        Self {
            executor,
            manager,
            query,
        }
    }

    pub fn command(&self) -> Option<(&'static str, Vec<String>)> {
        let words = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<_>>();
        match self.manager {
            PackageManager::Apt => {
                let mut args = words(&["search", "--names-only", "--"]);
                args.push(self.query.regex());
                Some(("apt-cache", args))
            }
            PackageManager::Dnf => {
                let mut args = words(&["-q", "repoquery", "--qf", "%{name}\t%{summary}\n"]);
                args.push(format!("*{}*", self.query.as_str()));
                Some(("dnf", args))
            }
            PackageManager::Apk => {
                let mut args = words(&["search", "-v", "--"]);
                args.push(self.query.as_str().to_string());
                Some(("apk", args))
            }
            _ => None,
        }
    }

    /// Empty for a manager that cannot be searched.
    pub async fn run(self) -> ExecResult<Vec<PackageCandidate>> {
        let Some((program, args)) = self.command() else {
            return Ok(Vec::new());
        };
        let output = self.executor.run(program, args).await?;
        Ok(parse_matches(self.manager, &output.stdout, &self.query))
    }
}

impl IntoCommand for PackageMatchesBuilder<'_> {
    fn build_str(&self) -> String {
        self.command().map_or_else(String::new, |(program, args)| {
            std::iter::once(program.to_string())
                .chain(args.iter().map(escape_arg))
                .collect::<Vec<_>>()
                .join(" ")
        })
    }
}

/// `name-1.2.3-r0` without its version and release.
fn apk_name(package: &str) -> Option<&str> {
    let (rest, _release) = package.rsplit_once('-')?;
    rest.rsplit_once('-').map(|(name, _version)| name)
}

fn candidate(manager: PackageManager, line: &str) -> Option<(&str, &str)> {
    match manager {
        PackageManager::Apt => line.split_once(" - "),
        PackageManager::Dnf => line.split_once('\t'),
        PackageManager::Apk => {
            let (package, summary) = line.split_once(" - ").unwrap_or((line, ""));
            Some((apk_name(package)?, summary))
        }
        _ => None,
    }
}

/// Names holding the query, the exact one first, then those starting with it, then the shortest.
pub fn parse_matches(manager: PackageManager, output: &str, query: &PackageQuery) -> Vec<PackageCandidate> {
    let wanted = query.as_str().to_ascii_lowercase();
    let mut seen = HashSet::new();
    let mut found: Vec<(u8, &str, &str)> = output
        .lines()
        .filter_map(|line| candidate(manager, line.trim_end()))
        .filter_map(|(name, summary)| {
            let lower = name.to_ascii_lowercase();
            let rank = match lower.find(&wanted)? {
                _ if lower == wanted => 0,
                0 => 1,
                _ => 2,
            };
            (!name.contains(char::is_whitespace) && seen.insert(name)).then_some((rank, name, summary.trim()))
        })
        .collect();
    found.sort_by_key(|&(rank, name, _)| (rank, name.len(), name));
    found
        .into_iter()
        .take(MAX_CANDIDATES)
        .map(|(_, name, summary)| PackageCandidate {
            name: name.to_string(),
            summary: summary.chars().take(200).collect(),
        })
        .collect()
}
