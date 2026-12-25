//! What each engine reports, and the rates between two reports.

use serde_json::Value;

/// One look at a database. Counters are cumulative since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub connections: Option<u64>,
    pub connection_limit: Option<u64>,
    pub size_bytes: Option<u64>,
    pub ops: Option<u64>,
    pub reads: Option<u64>,
    pub writes: Option<u64>,
    pub hits: Option<u64>,
    pub misses: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rates {
    pub ops: Option<f64>,
    pub reads: Option<f64>,
    pub writes: Option<f64>,
    /// Percent of lookups answered from memory; `None` without any traffic.
    pub hit_ratio: Option<f64>,
}

/// Rates since `before`, `seconds` ago. A counter that went back was reset, so it has no rate.
pub fn rates(now: &Reading, before: &Reading, seconds: f64) -> Rates {
    let delta = |now: Option<u64>, before: Option<u64>| now?.checked_sub(before?);
    let rate = |now, before| {
        delta(now, before)
            .filter(|_| seconds > 0.0)
            .map(|change| change as f64 / seconds)
    };
    let hits = delta(now.hits, before.hits);
    let misses = delta(now.misses, before.misses);
    let hit_ratio = hits.zip(misses).and_then(|(hits, misses)| {
        let total = hits.checked_add(misses).filter(|total| *total > 0)?;
        Some(hits as f64 / total as f64 * 100.0)
    });
    Rates {
        ops: rate(now.ops, before.ops),
        reads: rate(now.reads, before.reads),
        writes: rate(now.writes, before.writes),
        hit_ratio,
    }
}

/// A count as engines write one: a JSON integer, a float or text.
pub fn count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64))
        .or_else(|| value.as_str()?.parse().ok())
}

/// The row of `pg_stat_database` totals, keyed by column.
pub fn postgres(row: &Value) -> Reading {
    let get = |name: &str| count(&row[name]);
    Reading {
        connections: get("connections"),
        connection_limit: get("max_connections"),
        size_bytes: get("size"),
        ops: get("tx"),
        reads: get("rows_read"),
        writes: get("rows_written"),
        hits: get("hits"),
        misses: get("misses"),
    }
}

/// `INFO`. `connected_clients` includes the connection asking.
pub fn redis(info: &str) -> Reading {
    let get = |name: &str| {
        info.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    Reading {
        connections: get("connected_clients").map(|clients| clients.saturating_sub(1)),
        connection_limit: get("maxclients"),
        size_bytes: get("used_memory"),
        ops: get("total_commands_processed"),
        hits: get("keyspace_hits"),
        misses: get("keyspace_misses"),
        ..Reading::default()
    }
}

/// The `serverStatus` reply.
pub fn mongo(status: &Value) -> Reading {
    let counters = &status["opcounters"];
    // The server supplies these, so the sums must not overflow.
    let sum = |names: &[&str]| {
        names
            .iter()
            .try_fold(0u64, |total, name| Some(total.saturating_add(count(&counters[*name])?)))
    };
    let cache = &status["wiredTiger"]["cache"];
    let requested = count(&cache["pages requested from the cache"]);
    let read_in = count(&cache["pages read into cache"]);
    let connections = count(&status["connections"]["current"]);
    Reading {
        connections,
        connection_limit: connections
            .zip(count(&status["connections"]["available"]))
            .map(|(current, available)| current.saturating_add(available)),
        ops: sum(&["insert", "query", "update", "delete", "getmore", "command"]),
        reads: sum(&["query", "getmore"]),
        writes: sum(&["insert", "update", "delete"]),
        hits: requested
            .zip(read_in)
            .map(|(requested, read)| requested.saturating_sub(read)),
        misses: read_in,
        ..Reading::default()
    }
}

/// The admin API's namespace statistics. libSQL has no connections or cache to report.
pub fn libsql(stats: &Value) -> Reading {
    Reading {
        ops: count(&stats["query_count"]),
        reads: count(&stats["rows_read_count"]),
        writes: count(&stats["rows_written_count"]),
        size_bytes: count(&stats["storage_bytes_used"]),
        ..Reading::default()
    }
}
