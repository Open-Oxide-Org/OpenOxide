use super::JailName;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogSource {
    Files(String),
    /// What Debian 13's `sshd` jail reads instead of a file.
    Journal(String),
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JailStatus {
    pub currently_failed: u64,
    pub total_failed: u64,
    pub currently_banned: u64,
    pub total_banned: u64,
    pub source: LogSource,
    /// Addresses or blocks, as fail2ban holds them.
    pub banned: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BanExpiry {
    pub ip: String,
    /// Host time; `None` for a permanent ban.
    pub until: Option<String>,
}

/// One jail's part of [`super::Fail2banCli::snapshot_of`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JailSnapshot {
    pub name: JailName,
    pub status: JailStatus,
    pub ignored: Vec<String>,
    pub expiries: Vec<BanExpiry>,
}

/// `Fail2Ban v1.0.2` → `1.0.2`.
pub fn parse_version(output: &str) -> Option<String> {
    let word = output
        .split_whitespace()
        .find(|word| word.trim_start_matches('v').starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))?;
    Some(word.trim_start_matches('v').to_string())
}

/// The value after `label:` in a status tree.
fn field<'a>(output: &'a str, label: &str) -> Option<&'a str> {
    output.lines().find_map(|line| {
        let entry = line.trim_start_matches(['|', '`', '-', ' ', '\t']);
        Some(entry.strip_prefix(label)?.strip_prefix(':')?.trim())
    })
}

/// The jails of a bare `status`; `None` when the output is something else.
pub fn parse_jail_list(output: &str) -> Option<Vec<JailName>> {
    let list = field(output, "Jail list")?;
    Some(
        list.split(',')
            .filter_map(|name| JailName::parse(name.trim()))
            .collect(),
    )
}

pub fn parse_jail_status(output: &str) -> Option<JailStatus> {
    let number = |label| field(output, label)?.parse().ok();
    let source = match (field(output, "File list"), field(output, "Journal matches")) {
        (Some(files), _) => LogSource::Files(files.to_string()),
        (None, Some(matches)) => LogSource::Journal(matches.to_string()),
        (None, None) => LogSource::Unknown,
    };
    Some(JailStatus {
        currently_failed: number("Currently failed")?,
        total_failed: number("Total failed")?,
        currently_banned: number("Currently banned")?,
        total_banned: number("Total banned")?,
        source,
        banned: field(output, "Banned IP list")?
            .split_whitespace()
            .map(str::to_string)
            .collect(),
    })
}

/// The entries of `get <jail> ignoreip`.
pub fn parse_ignore_list(output: &str) -> Vec<String> {
    output
        .lines()
        .skip_while(|line| !line.trim_end().ends_with("are ignored:"))
        .skip(1)
        .map_while(|line| {
            let entry = line.strip_prefix("|- ").or_else(|| line.strip_prefix("`- "))?;
            Some(entry.trim().to_string())
        })
        .collect()
}

/// `203.0.113.7 \t2026-12-26 21:18:02 + 600 = 2026-12-26 21:28:02`, with `+ -1` for a permanent ban.
pub fn parse_banned_times(output: &str) -> Vec<BanExpiry> {
    output
        .lines()
        .filter_map(|line| {
            let (ip, times) = line.split_once(char::is_whitespace)?;
            let (start, until) = times.split_once(" = ")?;
            let (_, duration) = start.split_once(" + ")?;
            Some(BanExpiry {
                ip: ip.to_string(),
                until: (!duration.trim().starts_with('-')).then(|| until.trim().to_string()),
            })
        })
        .collect()
}

/// The names after `The jail x has the following actions:`.
pub fn parse_actions(output: &str) -> Vec<String> {
    output
        .lines()
        .skip_while(|line| !line.trim_end().ends_with("actions:"))
        .skip(1)
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// How many entries `set <jail> banip|unbanip` changed; `0` means there was nothing to do.
pub fn parse_affected(output: &str) -> Option<u64> {
    output.lines().rev().find_map(|line| line.trim().parse().ok())
}

pub fn parse_jail_snapshots(output: &str) -> Vec<JailSnapshot> {
    const HEADER: &str = "Status for the jail:";
    output
        .split(HEADER)
        .skip(1)
        .filter_map(|block| {
            let (name, rest) = block.split_once('\n')?;
            Some(JailSnapshot {
                name: JailName::parse(name.trim())?,
                status: parse_jail_status(rest)?,
                ignored: parse_ignore_list(rest),
                expiries: parse_banned_times(rest),
            })
        })
        .collect()
}
