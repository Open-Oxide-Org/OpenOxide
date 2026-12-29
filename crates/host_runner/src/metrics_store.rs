//! Seven days of usage history in a SQLite file on the host. One row a minute is averaged into ever
//! coarser tiers, and each tier is kept only as long as a range reads it, so the file stays small.
//! Every sample averages the interval `(at - period, at]`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use agent_proto::rpc::{
    ContainerHistoryPoint, ContainerSeries, DatabaseHistoryPoint, DatabaseSeries, DbMetricsStatus, DbStudioEngine,
    GetMetricsHistoryResponse, MetricsRange, ServerHistoryPoint,
};
use rusqlite::{Connection, ErrorCode, Result, Row, params};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS server_samples (
    tier INTEGER NOT NULL,
    at INTEGER NOT NULL,
    cpu REAL NOT NULL,
    cpu_max REAL NOT NULL,
    mem_used INTEGER NOT NULL,
    mem_used_max INTEGER NOT NULL,
    mem_total INTEGER NOT NULL,
    disk_used INTEGER NOT NULL,
    disk_total INTEGER NOT NULL,
    load1 REAL NOT NULL,
    net_rx INTEGER NOT NULL,
    net_tx INTEGER NOT NULL,
    net_rx_rate REAL NOT NULL,
    net_tx_rate REAL NOT NULL,
    containers_running INTEGER NOT NULL,
    PRIMARY KEY (tier, at)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS container_samples (
    tier INTEGER NOT NULL,
    at INTEGER NOT NULL,
    name TEXT NOT NULL,
    cpu REAL NOT NULL,
    cpu_max REAL NOT NULL,
    mem_used INTEGER NOT NULL,
    mem_max INTEGER NOT NULL,
    mem_limit INTEGER NOT NULL,
    net_rx_rate REAL NOT NULL,
    net_tx_rate REAL NOT NULL,
    block_read_rate REAL NOT NULL,
    block_write_rate REAL NOT NULL,
    PRIMARY KEY (tier, at, name)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS db_samples (
    tier INTEGER NOT NULL,
    at INTEGER NOT NULL,
    name TEXT NOT NULL,
    engine INTEGER NOT NULL,
    connections REAL,
    connections_max REAL,
    connection_limit INTEGER,
    ops_rate REAL,
    ops_max REAL,
    read_rate REAL,
    write_rate REAL,
    hit_ratio REAL,
    size_bytes INTEGER,
    PRIMARY KEY (tier, at, name)
) WITHOUT ROWID;
";

// Every statement names its columns, so a table that no longer matches fails instead of shifting values.
macro_rules! server_columns {
    () => {
        "tier, at, cpu, cpu_max, mem_used, mem_used_max, mem_total, disk_used, disk_total, \
         load1, net_rx, net_tx, net_rx_rate, net_tx_rate, containers_running"
    };
}
macro_rules! container_columns {
    () => {
        "tier, at, name, cpu, cpu_max, mem_used, mem_max, mem_limit, \
         net_rx_rate, net_tx_rate, block_read_rate, block_write_rate"
    };
}
macro_rules! database_columns {
    () => {
        "tier, at, name, engine, connections, connections_max, connection_limit, \
         ops_rate, ops_max, read_rate, write_rate, hit_ratio, size_bytes"
    };
}

/// `?1` is the tier (its period), `?2` its source; `(?3, ?4]` covers whole finished intervals.
const ROLL_UP_SERVER: &str = concat!(
    "INSERT OR REPLACE INTO server_samples (",
    server_columns!(),
    ")
SELECT ?1, (at + ?1 - 1) / ?1 * ?1 AS ends_at,
    AVG(cpu), MAX(cpu_max), CAST(AVG(mem_used) AS INTEGER), MAX(mem_used_max), MAX(mem_total),
    CAST(AVG(disk_used) AS INTEGER), MAX(disk_total), AVG(load1), MAX(net_rx), MAX(net_tx),
    AVG(net_rx_rate), AVG(net_tx_rate), CAST(ROUND(AVG(containers_running)) AS INTEGER)
FROM server_samples WHERE tier = ?2 AND at > ?3 AND at <= ?4 GROUP BY ends_at"
);

const ROLL_UP_CONTAINERS: &str = concat!(
    "INSERT OR REPLACE INTO container_samples (",
    container_columns!(),
    ")
SELECT ?1, (at + ?1 - 1) / ?1 * ?1 AS ends_at, name,
    AVG(cpu), MAX(cpu_max), CAST(AVG(mem_used) AS INTEGER), MAX(mem_max), MAX(mem_limit),
    AVG(net_rx_rate), AVG(net_tx_rate), AVG(block_read_rate), AVG(block_write_rate)
FROM container_samples WHERE tier = ?2 AND at > ?3 AND at <= ?4 GROUP BY ends_at, name"
);

const ROLL_UP_DATABASES: &str = concat!(
    "INSERT OR REPLACE INTO db_samples (",
    database_columns!(),
    ")
SELECT ?1, (at + ?1 - 1) / ?1 * ?1 AS ends_at, name, MAX(engine),
    AVG(connections), MAX(connections_max), MAX(connection_limit),
    AVG(ops_rate), MAX(ops_max), AVG(read_rate), AVG(write_rate), AVG(hit_ratio), MAX(size_bytes)
FROM db_samples WHERE tier = ?2 AND at > ?3 AND at <= ?4 GROUP BY ends_at, name"
);

/// One database's sample; `point` is absent while it cannot be read.
pub struct DatabaseSample {
    pub name: String,
    pub engine: DbStudioEngine,
    pub status: DbMetricsStatus,
    pub point: Option<DatabaseHistoryPoint>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    OneMinute,
    TenMinutes,
    TwentyMinutes,
    TwoHours,
}

impl Tier {
    /// Ordered so that every source tier comes before the tier built from it.
    pub const ALL: [Self; 4] = [Self::OneMinute, Self::TenMinutes, Self::TwentyMinutes, Self::TwoHours];

    /// Seconds one sample covers; also the tier's key in the tables.
    pub fn period(self) -> i64 {
        match self {
            Self::OneMinute => 60,
            Self::TenMinutes => 600,
            Self::TwentyMinutes => 1200,
            Self::TwoHours => 2 * HOUR,
        }
    }

    pub fn retention(self) -> i64 {
        match self {
            Self::OneMinute => 3 * HOUR,
            Self::TenMinutes => 12 * HOUR,
            Self::TwentyMinutes => DAY,
            Self::TwoHours => 7 * DAY,
        }
    }

    fn source(self) -> Option<Self> {
        match self {
            Self::OneMinute => None,
            Self::TenMinutes => Some(Self::OneMinute),
            Self::TwentyMinutes => Some(Self::TenMinutes),
            Self::TwoHours => Some(Self::TwentyMinutes),
        }
    }
}

/// The tier and seconds a range reads.
fn window(range: MetricsRange) -> (Tier, i64) {
    match range {
        MetricsRange::Unspecified | MetricsRange::Hour => (Tier::OneMinute, HOUR),
        MetricsRange::HalfDay => (Tier::TenMinutes, 12 * HOUR),
        MetricsRange::Day => (Tier::TwentyMinutes, DAY),
        MetricsRange::Week => (Tier::TwoHours, 7 * DAY),
    }
}

pub struct MetricsStore {
    path: PathBuf,
    db: Mutex<Connection>,
    /// What became of each database on the latest pass; not worth keeping across restarts.
    databases: Mutex<BTreeMap<String, (DbStudioEngine, DbMetricsStatus)>>,
}

impl MetricsStore {
    /// Opens or creates the file. An unreadable one is replaced: history is not worth a manual repair.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).map_err(|error| {
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                    Some(format!("{}: {error}", directory.display())),
                )
            })?;
        }
        let db = match connect(path) {
            Err(error) if unreadable(&error) => replace(path, &error)?,
            result => result?,
        };
        Ok(Self {
            path: path.to_path_buf(),
            db: Mutex::new(db),
            databases: Mutex::default(),
        })
    }

    /// Stores one minute, rolls up every interval it finished and drops expired rows.
    pub fn record(&self, server: &ServerHistoryPoint, containers: &[(String, ContainerHistoryPoint)]) -> Result<()> {
        self.record_all(server, containers, &[])
    }

    pub fn record_all(
        &self,
        server: &ServerHistoryPoint,
        containers: &[(String, ContainerHistoryPoint)],
        databases: &[DatabaseSample],
    ) -> Result<()> {
        *self.databases.lock().unwrap_or_else(|e| e.into_inner()) = databases
            .iter()
            .map(|sample| (sample.name.clone(), (sample.engine, sample.status)))
            .collect();
        self.recovering(|db| insert(db, server, containers, databases))
    }

    /// Runs `operation`, and once more on an empty store if the file turns out to be damaged: damage
    /// past the schema opens fine and only shows once a read or write reaches it.
    fn recovering<T>(&self, mut operation: impl FnMut(&mut Connection) -> Result<T>) -> Result<T> {
        let mut db = self.lock();
        match operation(&mut db) {
            Err(error) if unreadable(&error) => {
                // Closed first: its files are about to be removed.
                *db = Connection::open_in_memory()?;
                *db = replace(&self.path, &error)?;
                operation(&mut db)
            }
            result => result,
        }
    }

    /// Samples of `range` up to `now`, oldest first. Rows from a clock that ran ahead stay hidden.
    pub fn history(
        &self,
        range: MetricsRange,
        include_containers: bool,
        now: i64,
    ) -> Result<GetMetricsHistoryResponse> {
        self.recovering(|db| read_history(db, range, include_containers, now))
    }

    /// Every database seen on the latest pass or sampled within `range`, ordered by name.
    pub fn database_history(&self, range: MetricsRange, now: i64) -> Result<Vec<DatabaseSeries>> {
        self.recovering(|db| self.read_database_history(db, range, now))
    }

    fn read_database_history(&self, db: &Connection, range: MetricsRange, now: i64) -> Result<Vec<DatabaseSeries>> {
        let (tier, seconds) = window(range);
        let mut series: BTreeMap<String, DatabaseSeries> = self
            .databases
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(name, (engine, status))| {
                let series = DatabaseSeries {
                    name: name.clone(),
                    engine: *engine,
                    status: *status,
                    points: Vec::new(),
                };
                (name.clone(), series)
            })
            .collect();
        let mut query = db.prepare_cached(concat!(
            "SELECT ",
            database_columns!(),
            " FROM db_samples WHERE tier = ?1 AND at > ?2 AND at <= ?3 ORDER BY name, at"
        ))?;
        let mut rows = query.query(params![tier.period(), now - seconds, now])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get("name")?;
            let engine = DbStudioEngine::from_code(row.get("engine")?);
            series
                .entry(name.clone())
                // A container that is gone has no status, only its past.
                .or_insert_with(|| DatabaseSeries {
                    name,
                    engine,
                    status: DbMetricsStatus::Unspecified,
                    points: Vec::new(),
                })
                .points
                .push(database_point(row)?);
        }
        Ok(series.into_values().collect())
    }

    /// SQLite's `cache_size`: negative values are KiB.
    pub fn cache_size(&self) -> Result<i64> {
        self.lock().query_row("PRAGMA cache_size", [], |row| row.get(0))
    }

    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn insert(
    db: &mut Connection,
    server: &ServerHistoryPoint,
    containers: &[(String, ContainerHistoryPoint)],
    databases: &[DatabaseSample],
) -> Result<()> {
    let tx = db.transaction()?;
    insert_server(&tx, server)?;
    for (name, point) in containers {
        insert_container(&tx, name, point)?;
    }
    for sample in databases {
        if let Some(point) = &sample.point {
            insert_database(&tx, &sample.name, sample.engine, point)?;
        }
    }
    maintain(&tx, server.timestamp)?;
    tx.commit()
}

fn read_history(
    db: &Connection,
    range: MetricsRange,
    include_containers: bool,
    now: i64,
) -> Result<GetMetricsHistoryResponse> {
    let (tier, seconds) = window(range);
    let span = params![tier.period(), now - seconds, now];
    let server_points = db
        .prepare_cached(concat!(
            "SELECT ",
            server_columns!(),
            " FROM server_samples WHERE tier = ?1 AND at > ?2 AND at <= ?3 ORDER BY at"
        ))?
        .query_map(span, server_point)?
        .collect::<Result<_>>()?;

    let mut container_series: Vec<ContainerSeries> = Vec::new();
    if include_containers {
        let mut query = db.prepare_cached(concat!(
            "SELECT ",
            container_columns!(),
            " FROM container_samples WHERE tier = ?1 AND at > ?2 AND at <= ?3 ORDER BY name, at"
        ))?;
        for row in query.query_map(span, container_point)? {
            let (name, point) = row?;
            match container_series.last_mut() {
                Some(series) if series.name == name => series.points.push(point),
                _ => container_series.push(ContainerSeries {
                    name,
                    points: vec![point],
                }),
            }
        }
    }
    Ok(GetMetricsHistoryResponse {
        server_points,
        container_series,
        database_series: Vec::new(),
        databases_supported: false,
    })
}

fn unreadable(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    )
}

/// Removes an unreadable store and starts an empty one.
fn replace(path: &Path, error: &rusqlite::Error) -> Result<Connection> {
    tracing::warn!(path = %path.display(), %error, "metrics history is unreadable; starting over");
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let _ = fs::remove_file(file);
    }
    connect(path)
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // A power cut may lose the last minutes, never the file.
    db.pragma_update(None, "synchronous", "NORMAL")?;
    // KiB when negative. The 2 MB default only fills with history nothing reads twice.
    db.pragma_update(None, "cache_size", -256)?;
    db.execute_batch(SCHEMA)?;
    Ok(db)
}

fn maintain(db: &Connection, now: i64) -> Result<()> {
    for tier in Tier::ALL {
        let Some(source) = tier.source() else { continue };
        let period = tier.period();
        let finished = (now - 1).div_euclid(period) * period;
        for (table, roll_up) in [
            ("server_samples", ROLL_UP_SERVER),
            ("container_samples", ROLL_UP_CONTAINERS),
            ("db_samples", ROLL_UP_DATABASES),
        ] {
            let done: i64 = db
                .prepare_cached(&format!(
                    "SELECT COALESCE(MAX(at), 0) FROM {table} WHERE tier = ?1 AND at <= ?2"
                ))?
                .query_row(params![period, now], |row| row.get(0))?;
            db.prepare_cached(roll_up)?
                .execute(params![period, source.period(), done, finished])?;
        }
    }
    for tier in Tier::ALL {
        for table in ["server_samples", "container_samples", "db_samples"] {
            db.prepare_cached(&format!("DELETE FROM {table} WHERE tier = ?1 AND at <= ?2"))?
                .execute(params![tier.period(), now - tier.retention()])?;
        }
    }
    Ok(())
}

/// SQLite integers are signed.
fn integer(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn insert_server(db: &Connection, p: &ServerHistoryPoint) -> Result<()> {
    db.prepare_cached(concat!(
        "INSERT OR REPLACE INTO server_samples (",
        server_columns!(),
        ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)"
    ))?
    .execute(params![
        Tier::OneMinute.period(),
        p.timestamp,
        p.cpu_percent,
        p.cpu_max,
        integer(p.mem_used),
        integer(p.mem_used_max),
        integer(p.mem_total),
        integer(p.disk_used),
        integer(p.disk_total),
        p.load1,
        integer(p.net_rx),
        integer(p.net_tx),
        p.net_rx_rate,
        p.net_tx_rate,
        p.containers_running,
    ])?;
    Ok(())
}

fn insert_container(db: &Connection, name: &str, p: &ContainerHistoryPoint) -> Result<()> {
    db.prepare_cached(concat!(
        "INSERT OR REPLACE INTO container_samples (",
        container_columns!(),
        ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
    ))?
    .execute(params![
        Tier::OneMinute.period(),
        p.timestamp,
        name,
        p.cpu_percent,
        p.cpu_max,
        integer(p.mem_used),
        integer(p.mem_max),
        integer(p.mem_limit),
        p.net_rx_rate,
        p.net_tx_rate,
        p.block_read_rate,
        p.block_write_rate,
    ])?;
    Ok(())
}

fn insert_database(db: &Connection, name: &str, engine: DbStudioEngine, p: &DatabaseHistoryPoint) -> Result<()> {
    db.prepare_cached(concat!(
        "INSERT OR REPLACE INTO db_samples (",
        database_columns!(),
        ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
    ))?
    .execute(params![
        Tier::OneMinute.period(),
        p.timestamp,
        name,
        engine as i32,
        p.connections,
        p.connections_max,
        p.connection_limit.map(integer),
        p.ops_rate,
        p.ops_max,
        p.read_rate,
        p.write_rate,
        p.hit_ratio,
        p.size_bytes.map(integer),
    ])?;
    Ok(())
}

fn database_point(row: &Row) -> Result<DatabaseHistoryPoint> {
    let whole = |column| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(column)?.map(|n| n.max(0) as u64));
    Ok(DatabaseHistoryPoint {
        timestamp: row.get("at")?,
        connections: row.get("connections")?,
        connections_max: row.get("connections_max")?,
        connection_limit: whole("connection_limit")?,
        ops_rate: row.get("ops_rate")?,
        ops_max: row.get("ops_max")?,
        read_rate: row.get("read_rate")?,
        write_rate: row.get("write_rate")?,
        hit_ratio: row.get("hit_ratio")?,
        size_bytes: whole("size_bytes")?,
    })
}

fn unsigned(row: &Row, column: &str) -> Result<u64> {
    Ok(row.get::<_, i64>(column)?.max(0) as u64)
}

fn server_point(row: &Row) -> Result<ServerHistoryPoint> {
    Ok(ServerHistoryPoint {
        timestamp: row.get("at")?,
        cpu_percent: row.get("cpu")?,
        cpu_max: row.get("cpu_max")?,
        mem_used: unsigned(row, "mem_used")?,
        mem_used_max: unsigned(row, "mem_used_max")?,
        mem_total: unsigned(row, "mem_total")?,
        disk_used: unsigned(row, "disk_used")?,
        disk_total: unsigned(row, "disk_total")?,
        load1: row.get("load1")?,
        net_rx: unsigned(row, "net_rx")?,
        net_tx: unsigned(row, "net_tx")?,
        net_rx_rate: row.get("net_rx_rate")?,
        net_tx_rate: row.get("net_tx_rate")?,
        containers_running: row.get("containers_running")?,
    })
}

fn container_point(row: &Row) -> Result<(String, ContainerHistoryPoint)> {
    let point = ContainerHistoryPoint {
        timestamp: row.get("at")?,
        cpu_percent: row.get("cpu")?,
        cpu_max: row.get("cpu_max")?,
        mem_used: unsigned(row, "mem_used")?,
        mem_max: unsigned(row, "mem_max")?,
        mem_limit: unsigned(row, "mem_limit")?,
        net_rx_rate: row.get("net_rx_rate")?,
        net_tx_rate: row.get("net_tx_rate")?,
        block_read_rate: row.get("block_read_rate")?,
        block_write_rate: row.get("block_write_rate")?,
    };
    Ok((row.get("name")?, point))
}
