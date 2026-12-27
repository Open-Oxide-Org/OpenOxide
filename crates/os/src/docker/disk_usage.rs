//! Typed `docker system df` report and Docker human-size parsing.

use crate::docker::{BuildCacheSummary, ContainerSummary, ImageSummary, VolumeSummary};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiskUsageCategory {
    pub total_count: u64,
    pub active_count: u64,
    pub size_bytes: u64,
    pub reclaimable_bytes: u64,
    pub reclaimable_percent: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DockerDiskUsage {
    pub images: DiskUsageCategory,
    pub containers: DiskUsageCategory,
    pub volumes: DiskUsageCategory,
    pub build_cache: DiskUsageCategory,
}

/// `docker system df --verbose`: every object with its size. All four keys must be present,
/// so that other output is an error rather than an empty report.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct DockerDiskUsageDetail {
    #[serde(deserialize_with = "null_as_empty")]
    pub images: Vec<ImageSummary>,
    #[serde(deserialize_with = "null_as_empty")]
    pub containers: Vec<ContainerSummary>,
    #[serde(deserialize_with = "null_as_empty")]
    pub volumes: Vec<VolumeSummary>,
    #[serde(deserialize_with = "null_as_empty")]
    pub build_cache: Vec<BuildCacheSummary>,
}

fn null_as_empty<'de, D: Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Vec<T>, D::Error> {
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Copy)]
enum UsageKind {
    Images,
    Containers,
    Volumes,
    BuildCache,
}

impl UsageKind {
    const ALL: [Self; 4] = [Self::Images, Self::Containers, Self::Volumes, Self::BuildCache];

    const fn label(self) -> &'static str {
        match self {
            Self::Images => "Images",
            Self::Containers => "Containers",
            Self::Volumes => "Local Volumes",
            Self::BuildCache => "Build Cache",
        }
    }
}

impl DockerDiskUsage {
    fn set(&mut self, kind: UsageKind, category: DiskUsageCategory) {
        match kind {
            UsageKind::Images => self.images = category,
            UsageKind::Containers => self.containers = category,
            UsageKind::Volumes => self.volumes = category,
            UsageKind::BuildCache => self.build_cache = category,
        }
    }

    pub fn total_size_bytes(&self) -> u64 {
        self.categories().map(|c| c.size_bytes).fold(0, u64::saturating_add)
    }

    pub fn total_reclaimable_bytes(&self) -> u64 {
        self.categories()
            .map(|c| c.reclaimable_bytes)
            .fold(0, u64::saturating_add)
    }

    fn categories(&self) -> impl Iterator<Item = &DiskUsageCategory> {
        [&self.images, &self.containers, &self.volumes, &self.build_cache].into_iter()
    }
}

/// Parses `docker system df --format '{{json .}}'`: one object per line, or a JSON array.
/// Returns `None` when no known category is present.
pub fn parse_disk_usage_json(output: &str) -> Option<DockerDiskUsage> {
    let trimmed = output.trim();
    let rows: Vec<Value> = serde_json::from_str(trimmed).unwrap_or_else(|_| {
        trimmed
            .lines()
            .filter_map(|line| serde_json::from_str(line.trim()).ok())
            .collect()
    });

    let mut usage = DockerDiskUsage::default();
    let mut found = false;
    for row in &rows {
        let text = |key: &str| match row.get(key) {
            Some(Value::String(value)) => value.clone(),
            Some(value) => value.to_string(),
            None => String::new(),
        };
        let kind = text("Type");
        let Some(kind) = UsageKind::ALL.into_iter().find(|k| k.label() == kind) else {
            continue;
        };
        usage.set(
            kind,
            category(
                &text("TotalCount"),
                &text("Active"),
                &text("Size"),
                &text("Reclaimable"),
            ),
        );
        found = true;
    }
    found.then_some(usage)
}

/// Parses the plain `docker system df` table printed by CLIs without `--format`.
pub fn parse_disk_usage_table(output: &str) -> Option<DockerDiskUsage> {
    let mut usage = DockerDiskUsage::default();
    let mut found = false;
    for line in output.lines() {
        let Some((kind, rest)) = UsageKind::ALL
            .into_iter()
            .find_map(|k| line.trim_start().strip_prefix(k.label()).map(|rest| (k, rest)))
        else {
            continue;
        };
        let columns: Vec<&str> = rest.split_whitespace().collect();
        let [total, active, size, reclaimable @ ..] = columns.as_slice() else {
            continue;
        };
        usage.set(kind, category(total, active, size, &reclaimable.join(" ")));
        found = true;
    }
    found.then_some(usage)
}

fn category(total: &str, active: &str, size: &str, reclaimable: &str) -> DiskUsageCategory {
    let size_bytes = parse_docker_size(size).unwrap_or(0);
    let (amount, percent) = match reclaimable.split_once('(') {
        Some((amount, percent)) => (amount, percent.trim_end_matches([')', '%', ' ']).parse().ok()),
        None => (reclaimable, None),
    };
    let reclaimable_bytes = parse_docker_size(amount).unwrap_or(0);
    DiskUsageCategory {
        total_count: total.trim().parse().unwrap_or(0),
        active_count: active.trim().parse().unwrap_or(0),
        size_bytes,
        reclaimable_bytes,
        // Docker omits the percentage for build cache and empty categories.
        reclaimable_percent: percent.unwrap_or_else(|| {
            if size_bytes == 0 {
                0.0
            } else {
                reclaimable_bytes as f64 / size_bytes as f64 * 100.0
            }
        }),
    }
}

/// Parses one Docker human size such as `0B`, `1.5kB` or `2GiB`.
pub fn parse_docker_size(value: &str) -> Option<u64> {
    let value = value.trim();
    let split = value.find(|c: char| !c.is_ascii_digit() && c != '.')?;
    let (number, unit) = value.split_at(split);
    let multiplier: u64 = match unit.trim_start().to_ascii_lowercase().as_str() {
        "b" => 1,
        "kb" => 1_000,
        "mb" => 1_000_000,
        "gb" => 1_000_000_000,
        "tb" => 1_000_000_000_000,
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        _ => return None,
    };
    let number: f64 = number.parse().ok()?;
    Some((number * multiplier as f64).round() as u64)
}

/// Bytes freed according to prune output (`Total reclaimed space:` or buildx's `Total:`),
/// or according to a bare size string. Output without either yields 0.
pub fn parse_reclaimed_bytes(output: &str) -> u64 {
    let totals: Vec<u64> = output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("Total reclaimed space:")
                .or_else(|| line.strip_prefix("Total:"))
        })
        .filter_map(parse_docker_size)
        .collect();
    if totals.is_empty() {
        parse_docker_size(output).unwrap_or(0)
    } else {
        totals.into_iter().fold(0, u64::saturating_add)
    }
}
