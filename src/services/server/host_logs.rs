//! A server's journal, read on demand. Nothing is stored or cached: logs can hold secrets.

use agent_proto::message::StreamKind;
use std::time::Duration;

use agent_proto::{AgentClient, Status};
use os::OsCli;
use os::exec::{CommandExecutor, ExecError, ExecStreamEvent, LocalExecutor};
use os::journal::{JournalEntry, JournalQuery, JournalSource, MAX_LINES, read_page};
use serde::Serialize;
use tokio::sync::mpsc;

use crate::http::dto::host_logs::{HostLogQuery, LogPreset, LogSource};
use crate::models::Server;
use crate::services::server::executor::ServerExecutor;

const TIMEOUT: Duration = Duration::from_secs(20);
/// What a page first loads; older entries are read as the reader scrolls back.
const PAGE_LINES: u32 = 100;

#[derive(Debug, thiserror::Error)]
pub enum HostLogError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    Unavailable(String),
}

#[derive(Debug, Serialize)]
pub struct HostLogEntry {
    pub cursor: String,
    pub time_us: u64,
    pub priority: Option<u8>,
    pub identifier: Option<String>,
    pub unit: Option<String>,
    pub pid: Option<u32>,
    pub message: String,
}

#[derive(Debug, Serialize)]
pub struct HostLogs {
    pub entries: Vec<HostLogEntry>,
    /// Where the next read should continue from; absent when this one found nothing.
    pub cursor: Option<String>,
    /// There may be entries before the first one here.
    pub has_older: bool,
    /// The journal is kept in memory, so nothing from before the last boot survives.
    pub volatile: bool,
}

fn journal_query(query: &HostLogQuery) -> Result<JournalQuery, HostLogError> {
    let source = match query.source.unwrap_or_default() {
        LogSource::System => JournalSource::System,
        LogSource::Kernel => JournalSource::Kernel,
        LogSource::Auth => JournalSource::Auth,
        LogSource::Unit => JournalSource::Unit(query.unit.as_deref().unwrap_or_default().trim().to_owned()),
    };
    let search = query.search.as_deref().map(str::trim).filter(|text| !text.is_empty());
    Ok(JournalQuery {
        source,
        priority: query.priority.map(Into::into),
        since: query.range.map(Into::into),
        oom_kills: query.preset == Some(LogPreset::OomKills),
        search: search.map(str::to_owned),
        lines: Some(query.lines.map_or(PAGE_LINES, |lines| lines.min(MAX_LINES))),
        after: query.after.clone(),
        before: query.before.clone(),
    })
}

/// Never the mailbox, which would write the output to the panel's disk.
async fn executor(server: &Server) -> Result<CommandExecutor, HostLogError> {
    ServerExecutor::new(server)
        .map_err(HostLogError::Unavailable)?
        .direct_script_executor()
        .await
        .map_err(HostLogError::Unavailable)
}

async fn bounded<T>(work: impl Future<Output = Result<T, HostLogError>>) -> Result<T, HostLogError> {
    tokio::time::timeout(TIMEOUT, work)
        .await
        .map_err(|_| HostLogError::Unavailable("The journal took too long to read. Try a shorter time range.".into()))?
}

fn failure(detail: String) -> HostLogError {
    let message = if detail.contains("pattern matching support") {
        "This host's journalctl cannot search. Clear the search and use Find in logs.".into()
    } else if detail.contains("journalctl: command not found") || detail.contains("journalctl: not found") {
        "This host does not run systemd, so it has no journal.".into()
    } else {
        detail
    };
    HostLogError::Unavailable(message)
}

fn exec_failure(error: ExecError) -> HostLogError {
    failure(error.to_string())
}

/// The host's own answer when it can give one.
async fn typed<T, F>(
    server: &Server,
    kind: StreamKind,
    call: impl FnOnce(AgentClient) -> F,
) -> Result<Option<T>, HostLogError>
where
    F: Future<Output = Result<T, Status>>,
{
    let executor = ServerExecutor::new(server).map_err(HostLogError::Unavailable)?;
    executor
        .typed(kind, call)
        .await
        .transpose()
        .map_err(|status| failure(status.message().to_owned()))
}

fn entry(entry: JournalEntry) -> HostLogEntry {
    HostLogEntry {
        cursor: entry.cursor,
        time_us: entry.time_us,
        priority: entry.priority,
        identifier: entry.identifier,
        unit: entry.unit,
        pid: entry.pid,
        message: entry.message,
    }
}

pub async fn read(server: &Server, query: &HostLogQuery) -> Result<HostLogs, HostLogError> {
    let request = journal_query(query)?;
    // Checked here whichever way it is read, so a bad query never reaches a host.
    let local = CommandExecutor::Local(LocalExecutor::new());
    request
        .builder(&local)
        .map_err(|error| HostLogError::Invalid(error.to_string()))?;

    bounded(async {
        let answered = typed(server, StreamKind::ReadJournal, async |client| {
            client.read_journal(request.clone()).await
        })
        .await?;
        let page = match answered.filter(|page| request.before.is_none() || page.paged_back) {
            Some(page) => page,
            None => {
                let executor = executor(server).await?;
                let journal = request
                    .builder(&executor)
                    .map_err(|error| HostLogError::Invalid(error.to_string()))?;
                read_page(&executor, journal).await.map_err(exec_failure)?
            }
        };
        let asked = request.lines.unwrap_or(PAGE_LINES) as usize;
        Ok(HostLogs {
            has_older: request.after.is_none() && page.entries.len() >= asked,
            cursor: page.entries.last().map(|entry| entry.cursor.clone()),
            entries: page.entries.into_iter().map(entry).collect(),
            volatile: page.volatile,
        })
    })
    .await
}

/// Refuses a query no host should be asked about.
pub fn check(query: &HostLogQuery) -> Result<(), HostLogError> {
    let local = CommandExecutor::Local(LocalExecutor::new());
    journal_query(query)?
        .builder(&local)
        .map(drop)
        .map_err(|error| HostLogError::Invalid(error.to_string()))
}

/// Sends what `query` matches as it is written, over the transport the shell reads use: a host's
/// command allow-list does not include `journalctl`.
pub async fn follow(server: &ServerExecutor, query: &HostLogQuery, output: mpsc::Sender<ExecStreamEvent>) {
    let followed = async {
        let executor = server
            .direct_script_executor()
            .await
            .map_err(HostLogError::Unavailable)?;
        let request = journal_query(query)?;
        let journal = request
            .builder(&executor)
            .map_err(|error| HostLogError::Invalid(error.to_string()))?;
        journal.follow(output).await.map_err(exec_failure)
    };
    if let Err(error) = followed.await {
        tracing::debug!(%error, "a followed journal ended");
    }
}

pub async fn units(server: &Server) -> Result<Vec<String>, HostLogError> {
    bounded(async {
        if let Some(list) = typed(server, StreamKind::ListJournalUnits, async |client| {
            client.list_journal_units().await
        })
        .await?
        {
            return Ok(list.units);
        }
        let executor = executor(server).await?;
        let units = OsCli::new(&executor)
            .journal_units()
            .run()
            .await
            .map_err(exec_failure)?;
        Ok(units.iter().map(|unit| unit.as_str().to_owned()).collect())
    })
    .await
}
