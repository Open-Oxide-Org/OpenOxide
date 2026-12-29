//! `journalctl`, read as JSON. Reads are bounded and paged by cursor; a follow only says when
//! there is more to read.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::escape_arg;
use crate::exec::script::IntoCommand;
use crate::exec::{CommandExecutor, ExecError, ExecExitStatus, ExecResult, ExecStreamEvent};

pub const DEFAULT_LINES: u32 = 200;
pub const MAX_LINES: u32 = 1000;
const MAX_MESSAGE_BYTES: usize = 4096;
const OUTPUT_FIELDS: &str = "MESSAGE,PRIORITY,SYSLOG_IDENTIFIER,_COMM,_PID,_SYSTEMD_UNIT";

/// The given level and everything more severe.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalPriority {
    Critical,
    Error,
    Warning,
    Notice,
    Info,
    Debug,
}

impl JournalPriority {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Critical => "crit",
            Self::Error => "err",
            Self::Warning => "warning",
            Self::Notice => "notice",
            Self::Info => "info",
            Self::Debug => "debug",
        }
    }
}

/// How far back to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalSince {
    Minutes(u32),
    Hours(u32),
    Days(u32),
}

impl JournalSince {
    /// The oldest time it still covers, in microseconds since the Unix epoch.
    fn floor_us(self, now: SystemTime) -> u64 {
        let seconds = match self {
            Self::Minutes(count) => u64::from(count) * 60,
            Self::Hours(count) => u64::from(count) * 3600,
            Self::Days(count) => u64::from(count) * 86_400,
        };
        let floor = now.checked_sub(Duration::from_secs(seconds)).unwrap_or(UNIX_EPOCH);
        floor
            .duration_since(UNIX_EPOCH)
            .map_or(0, |age| u64::try_from(age.as_micros()).unwrap_or(u64::MAX))
    }

    fn value(self) -> String {
        match self {
            Self::Minutes(count) => format!("-{count}min"),
            Self::Hours(count) => format!("-{count}h"),
            Self::Days(count) => format!("-{count}d"),
        }
    }
}

/// A unit name that cannot be read as an option or a glob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalUnit(String);

impl JournalUnit {
    pub fn parse(name: &str) -> Option<Self> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || ":-_.@\\".contains(c);
        let valid = !name.is_empty() && name.len() <= 256 && !name.starts_with('-') && name.chars().all(allowed);
        valid.then(|| Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The position of an entry, as journalctl printed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalCursor(String);

impl JournalCursor {
    pub fn parse(cursor: &str) -> Option<Self> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || "=;_-".contains(c);
        let valid = !cursor.is_empty() && cursor.len() <= 512 && cursor.chars().all(allowed);
        valid.then(|| Self(cursor.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum JournalPattern {
    Text(String),
    OomKills,
}

impl JournalPattern {
    fn regex(&self) -> String {
        match self {
            // Escaped, so what was typed is searched for literally.
            Self::Text(text) => text
                .chars()
                .flat_map(|c| {
                    let escape = c.is_ascii_punctuation() || c == ' ';
                    escape.then_some('\\').into_iter().chain([c])
                })
                .collect(),
            Self::OomKills => {
                "out of memory|oom-kill|invoked oom-killer|killed by the OOM killer|oom_reaper".to_owned()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub cursor: String,
    /// Microseconds since the Unix epoch.
    pub time_us: u64,
    /// Syslog severity, 0 (emergency) to 7 (debug).
    pub priority: Option<u8>,
    pub identifier: Option<String>,
    pub unit: Option<String>,
    pub pid: Option<u32>,
    pub message: String,
}

pub struct JournalBuilder<'a> {
    executor: &'a CommandExecutor,
    unit: Option<JournalUnit>,
    kernel: bool,
    auth: bool,
    priority: Option<JournalPriority>,
    since: Option<JournalSince>,
    pattern: Option<JournalPattern>,
    lines: u32,
    after_cursor: Option<JournalCursor>,
    before_cursor: Option<JournalCursor>,
}

impl<'a> JournalBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor) -> Self {
        Self {
            executor,
            unit: None,
            kernel: false,
            auth: false,
            priority: None,
            since: None,
            pattern: None,
            lines: DEFAULT_LINES,
            after_cursor: None,
            before_cursor: None,
        }
    }

    pub fn unit(mut self, unit: JournalUnit) -> Self {
        self.unit = Some(unit);
        self
    }

    /// Kernel messages of every boot kept; `journalctl -k` would stop at the current one.
    pub fn kernel(mut self) -> Self {
        self.kernel = true;
        self
    }

    /// The syslog `auth` and `authpriv` facilities: sshd, sudo, PAM, logins.
    pub fn auth(mut self) -> Self {
        self.auth = true;
        self
    }

    pub fn priority(mut self, priority: JournalPriority) -> Self {
        self.priority = Some(priority);
        self
    }

    pub fn since(mut self, since: JournalSince) -> Self {
        self.since = Some(since);
        self
    }

    /// Entries whose message contains `text`, ignoring case.
    pub fn grep(mut self, text: impl Into<String>) -> Self {
        self.pattern = Some(JournalPattern::Text(text.into()));
        self
    }

    pub fn oom_kills(mut self) -> Self {
        self.pattern = Some(JournalPattern::OomKills);
        self
    }

    pub fn lines(mut self, lines: u32) -> Self {
        self.lines = lines.clamp(1, MAX_LINES);
        self
    }

    /// Only what was written after `cursor`, oldest first. Replaces `since`, which journalctl
    /// refuses to combine with it.
    pub fn after_cursor(mut self, cursor: JournalCursor) -> Self {
        self.after_cursor = Some(cursor);
        self
    }

    /// The newest entries written before `cursor`. journalctl cannot bound this by time, so
    /// `since` is applied to what it returns.
    pub fn before_cursor(mut self, cursor: JournalCursor) -> Self {
        self.before_cursor = Some(cursor);
        self
    }

    pub fn argv(&self) -> Vec<String> {
        let mut argv = vec![
            "--quiet".to_owned(),
            "--no-pager".to_owned(),
            "--output=json".to_owned(),
            format!("--output-fields={OUTPUT_FIELDS}"),
            format!("--lines={}", self.lines),
        ];
        if let Some(unit) = &self.unit {
            argv.push(format!("--unit={}", unit.as_str()));
        }
        if let Some(priority) = self.priority {
            argv.push(format!("--priority={}", priority.name()));
        }
        match (&self.before_cursor, &self.after_cursor, self.since) {
            // Reading backwards, "after" the cursor is what came before it.
            (Some(cursor), _, _) => {
                argv.push("--reverse".to_owned());
                argv.push(format!("--after-cursor={}", cursor.as_str()));
            }
            (None, Some(cursor), _) => argv.push(format!("--after-cursor={}", cursor.as_str())),
            (None, None, Some(since)) => argv.push(format!("--since={}", since.value())),
            (None, None, None) => {}
        }
        if let Some(pattern) = &self.pattern {
            argv.push(format!("--grep={}", pattern.regex()));
            argv.push("--case-sensitive=false".to_owned());
        }
        if self.kernel {
            argv.push("_TRANSPORT=kernel".to_owned());
        }
        if self.auth {
            argv.push("SYSLOG_FACILITY=4".to_owned());
            argv.push("SYSLOG_FACILITY=10".to_owned());
        }
        argv
    }

    /// What [`follow`](Self::follow) runs: the same source and filters from the newest match on.
    /// Time bounds and cursors belong to reads, so they are left out.
    pub fn follow_argv(mut self) -> Vec<String> {
        self.since = None;
        self.after_cursor = None;
        self.before_cursor = None;
        self.lines = 1;
        let mut argv = vec!["--follow".to_owned()];
        argv.extend(self.argv());
        argv
    }

    /// Streams matching entries as they are written, starting with the newest one. It runs until
    /// the executor's deadline or until the returned future is dropped.
    pub async fn follow(self, sender: mpsc::Sender<ExecStreamEvent>) -> ExecResult<ExecExitStatus> {
        let executor = self.executor;
        executor.run_stream("journalctl", self.follow_argv(), sender).await
    }

    /// The matching entries, oldest first.
    pub async fn run(self) -> ExecResult<Vec<JournalEntry>> {
        match self.executor.run("journalctl", self.argv()).await {
            Ok(output) => {
                let mut entries = parse_journal(&output.stdout);
                if let (Some(_), Some(since)) = (&self.before_cursor, self.since) {
                    let floor = since.floor_us(SystemTime::now());
                    entries.retain(|entry| entry.time_us >= floor);
                }
                Ok(entries)
            }
            // `--grep` exits 1, silently, when nothing matched.
            Err(ExecError::CommandFailed { code: Some(1), stderr })
                if self.pattern.is_some() && stderr.trim().is_empty() =>
            {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }
}

impl IntoCommand for JournalBuilder<'_> {
    fn build_str(&self) -> String {
        std::iter::once("journalctl".to_owned())
            .chain(self.argv().iter().map(escape_arg))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

pub const MAX_SEARCH_CHARS: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalSource {
    #[default]
    System,
    Kernel,
    Auth,
    Unit(String),
}

/// One bounded read as it travels; nothing in it is trusted until [`JournalQuery::builder`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalQuery {
    pub source: JournalSource,
    pub priority: Option<JournalPriority>,
    pub since: Option<JournalSince>,
    pub search: Option<String>,
    /// Takes the place of `search`.
    pub oom_kills: bool,
    pub lines: Option<u32>,
    /// The cursor of the last entry already read.
    pub after: Option<String>,
    /// The cursor of the oldest entry already read, to read what came before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidJournalQuery {
    #[error("Pick a unit to read its logs.")]
    Unit,
    #[error("That log position is not valid.")]
    Cursor,
    #[error("Search for up to 200 characters on one line.")]
    Search,
}

impl JournalQuery {
    pub fn builder<'a>(&self, executor: &'a CommandExecutor) -> Result<JournalBuilder<'a>, InvalidJournalQuery> {
        let mut journal = JournalBuilder::new(executor);
        match &self.source {
            JournalSource::System => {}
            JournalSource::Kernel => journal = journal.kernel(),
            JournalSource::Auth => journal = journal.auth(),
            JournalSource::Unit(name) => {
                journal = journal.unit(JournalUnit::parse(name).ok_or(InvalidJournalQuery::Unit)?);
            }
        }
        if let Some(priority) = self.priority {
            journal = journal.priority(priority);
        }
        if let Some(since) = self.since {
            journal = journal.since(since);
        }
        match &self.search {
            _ if self.oom_kills => journal = journal.oom_kills(),
            Some(text) if text.chars().count() > MAX_SEARCH_CHARS || text.chars().any(char::is_control) => {
                return Err(InvalidJournalQuery::Search);
            }
            Some(text) => journal = journal.grep(text),
            None => {}
        }
        if let Some(lines) = self.lines {
            journal = journal.lines(lines);
        }
        if let Some(before) = &self.before {
            journal = journal.before_cursor(JournalCursor::parse(before).ok_or(InvalidJournalQuery::Cursor)?);
        }
        if let Some(after) = &self.after {
            journal = journal.after_cursor(JournalCursor::parse(after).ok_or(InvalidJournalQuery::Cursor)?);
        }
        Ok(journal)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalPage {
    pub entries: Vec<JournalEntry>,
    /// The journal is kept in memory, so nothing from before the last boot survives.
    pub volatile: bool,
    /// The read honoured `before`; a host too old to know it answers with the newest entries.
    #[serde(default)]
    pub paged_back: bool,
}

impl JournalPage {
    /// Drops entries until the page serializes within `bytes`: a follow keeps the oldest, so its
    /// cursor resumes at the first one dropped; a fresh read keeps the newest.
    pub fn fit(&mut self, bytes: usize, following: bool) {
        let size = |entry: &JournalEntry| serde_json::to_vec(entry).map_or(0, |json| json.len() + 1);
        let mut left = bytes;
        let mut fits = |entry: &JournalEntry| match left.checked_sub(size(entry)) {
            Some(rest) => {
                left = rest;
                true
            }
            None => {
                left = 0;
                false
            }
        };
        if following {
            let kept = self.entries.iter().take_while(|entry| fits(entry)).count();
            self.entries.truncate(kept);
        } else {
            let kept = self.entries.iter().rev().take_while(|entry| fits(entry)).count();
            self.entries.drain(..self.entries.len() - kept);
        }
    }
}

pub async fn read_page(executor: &CommandExecutor, journal: JournalBuilder<'_>) -> ExecResult<JournalPage> {
    let paged_back = journal.before_cursor.is_some();
    let following = journal.after_cursor.is_some() || paged_back;
    let entries = journal.run().await?;
    let volatile = entries.is_empty()
        && !following
        && crate::OsCli::new(executor)
            .dir("/var/log/journal")
            .exists()
            .run()
            .await
            .is_err();
    Ok(JournalPage {
        entries,
        volatile,
        paged_back,
    })
}

/// The units that have written to the journal.
pub struct JournalUnitsBuilder<'a> {
    executor: &'a CommandExecutor,
}

impl<'a> JournalUnitsBuilder<'a> {
    pub fn new(executor: &'a CommandExecutor) -> Self {
        Self { executor }
    }

    pub async fn run(self) -> ExecResult<Vec<JournalUnit>> {
        let output = self
            .executor
            .run("journalctl", ["--quiet", "--no-pager", "--field=_SYSTEMD_UNIT"])
            .await?;
        Ok(parse_units(&output.stdout))
    }
}

pub fn parse_units(output: &str) -> Vec<JournalUnit> {
    let mut units: Vec<JournalUnit> = output
        .lines()
        .filter_map(|line| JournalUnit::parse(line.trim()))
        // One per login or container, which would bury the services.
        .filter(|unit| !unit.as_str().ends_with(".scope"))
        .collect();
    units.sort_by(|a, b| a.0.cmp(&b.0));
    units.dedup();
    units
}

/// Reads `--output=json`, one object per line, oldest first. Lines that are not entries are skipped.
pub fn parse_journal(output: &str) -> Vec<JournalEntry> {
    let mut entries: Vec<JournalEntry> = output.lines().filter_map(parse_entry).collect();
    // `--grep` with `--lines` prints newest first.
    entries.sort_by_key(|entry| entry.time_us);
    entries
}

fn parse_entry(line: &str) -> Option<JournalEntry> {
    let value: Value = serde_json::from_str(line).ok()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    Some(JournalEntry {
        cursor: text("__CURSOR")?.to_owned(),
        time_us: text("__REALTIME_TIMESTAMP")?.parse().ok()?,
        priority: text("PRIORITY").and_then(|level| level.parse().ok()),
        identifier: text("SYSLOG_IDENTIFIER").or_else(|| text("_COMM")).map(str::to_owned),
        unit: text("_SYSTEMD_UNIT").map(str::to_owned),
        pid: text("_PID").and_then(|pid| pid.parse().ok()),
        message: message(value.get("MESSAGE")),
    })
}

/// A string; an array of bytes when it is not printable UTF-8; an array of either when the field
/// repeats; `null` when journalctl held it back for its size.
fn message(value: Option<&Value>) -> String {
    let mut text = match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => match items.iter().map(byte).collect::<Option<Vec<u8>>>() {
            Some(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            None => items
                .iter()
                .map(|item| message(Some(item)))
                .collect::<Vec<_>>()
                .join("\n"),
        },
        _ => "[message too large to show]".to_owned(),
    };
    if text.len() > MAX_MESSAGE_BYTES {
        text.truncate(text.floor_char_boundary(MAX_MESSAGE_BYTES));
        text.push('…');
    }
    text
}

fn byte(value: &Value) -> Option<u8> {
    value.as_u64().and_then(|byte| u8::try_from(byte).ok())
}
