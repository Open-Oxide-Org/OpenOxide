//! A bounded buffer of traces. Each kind has its own quota, so a tick that runs every second cannot
//! push out the requests and jobs.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_SPANS_PER_TRACE: usize = 1000;
const MAX_IGNORED: usize = 4096;
/// The newest notable spans one poll carries.
const MAX_FEED_SPANS: usize = 2000;
/// The inspector's own polling, which would otherwise fill the buffer with itself.
const OWN_ROUTE: &str = "/dev/inspector";
const MEGABYTE: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Request,
    Job,
    Command,
    Schedule,
    Tick,
    Workflow,
    Db,
    Cache,
    Http,
    Reverb,
    HostOp,
    Other,
}

impl SpanKind {
    /// Whether a tab lists spans of this kind on their own.
    fn is_notable(self) -> bool {
        matches!(
            self,
            Self::Job | Self::Db | Self::Cache | Self::Http | Self::Reverb | Self::HostOp
        )
    }
}

/// A span with only what may be shown.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Span {
    pub trace_id: String,
    pub span_id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: SpanKind,
    pub start_us: u64,
    pub duration_us: u64,
    pub error: bool,
    pub attributes: BTreeMap<String, String>,
}

impl Span {
    fn size(&self) -> usize {
        let attributes: usize = self.attributes.iter().map(|(k, v)| k.len() + v.len() + 48).sum();
        std::mem::size_of::<Self>() + self.name.len() + 80 + attributes
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Request,
    Job,
    Tick,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct Quota {
    pub traces: usize,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub requests: Quota,
    pub jobs: Quota,
    pub ticks: Quota,
    pub other: Quota,
}

impl Default for Limits {
    /// 500 traces and 32 MB in all.
    fn default() -> Self {
        let quota = |traces, megabytes| Quota {
            traces,
            bytes: megabytes * MEGABYTE,
        };
        Self {
            requests: quota(200, 14),
            jobs: quota(150, 12),
            ticks: quota(50, 2),
            other: quota(100, 4),
        }
    }
}

impl Limits {
    fn of(&self, category: Category) -> Quota {
        match category {
            Category::Request => self.requests,
            Category::Job => self.jobs,
            Category::Tick => self.ticks,
            Category::Other => self.other,
        }
    }
}

struct Entry {
    spans: Vec<(u64, Span)>,
    bytes: usize,
    category: Category,
    updated: u64,
}

impl Entry {
    fn root(&self) -> Option<&Span> {
        self.spans
            .iter()
            .map(|(_, span)| span)
            .find(|span| span.parent_id.is_none())
    }

    fn categorize(&self) -> Category {
        let root = self.root().map(|span| span.kind);
        match root {
            Some(SpanKind::Request) => Category::Request,
            _ if self.spans.iter().any(|(_, span)| span.kind == SpanKind::Job) => Category::Job,
            Some(SpanKind::Tick) => Category::Tick,
            _ => Category::Other,
        }
    }

    fn summary(&self, id: &str) -> Summary {
        let spans = || self.spans.iter().map(|(_, span)| span);
        let start_us = spans().map(|span| span.start_us).min().unwrap_or(0);
        let end_us = spans().map(|span| span.start_us + span.duration_us).max().unwrap_or(0);
        let root = self.root();
        let first = root.or_else(|| spans().min_by_key(|span| span.start_us));
        let count = |kind| spans().filter(|span| span.kind == kind).count();
        Summary {
            id: id.to_string(),
            name: first.map(|span| span.name.clone()).unwrap_or_default(),
            kind: first.map_or(SpanKind::Other, |span| span.kind),
            status: first.and_then(|span| span.attributes.get("http.response.status_code").cloned()),
            outcome: spans().find_map(|span| span.attributes.get("openoxide.job.outcome").cloned()),
            start_us,
            duration_us: end_us.saturating_sub(start_us),
            spans: self.spans.len(),
            queries: count(SpanKind::Db),
            host_calls: count(SpanKind::HostOp),
            error: spans().any(|span| span.error),
            complete: root.is_some(),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub id: String,
    pub name: String,
    pub kind: SpanKind,
    pub status: Option<String>,
    pub outcome: Option<String>,
    pub start_us: u64,
    pub duration_us: u64,
    pub spans: usize,
    pub queries: usize,
    pub host_calls: usize,
    pub error: bool,
    /// Whether the root span has arrived; a span is exported only when it ends.
    pub complete: bool,
}

/// What changed since a cursor.
#[derive(Debug, Serialize)]
pub struct Feed {
    /// Changes when the buffer is cleared or the process restarts: everything held is then stale.
    pub epoch: u64,
    pub cursor: u64,
    /// Every trace still held, so evicted ones can be dropped.
    pub ids: Vec<String>,
    pub traces: Vec<Summary>,
    pub spans: Vec<Span>,
}

pub struct Store {
    limits: Limits,
    traces: HashMap<String, Entry>,
    ignored: HashSet<String>,
    ignored_order: VecDeque<String>,
    seq: u64,
    epoch: u64,
}

impl Default for Store {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

impl Store {
    pub fn new(limits: Limits) -> Self {
        let epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            limits,
            traces: HashMap::new(),
            ignored: HashSet::new(),
            ignored_order: VecDeque::new(),
            seq: 0,
            epoch: u64::try_from(epoch.as_millis()).unwrap_or(0),
        }
    }

    pub fn ingest(&mut self, spans: impl IntoIterator<Item = Span>) {
        let mut touched = HashSet::new();
        for span in spans {
            if self.ignored.contains(&span.trace_id) {
                continue;
            }
            if is_own_poll(&span) || is_own_lookup(&span) {
                self.ignore(span.trace_id);
                continue;
            }
            // An operation that sent nothing to a server.
            if span.kind == SpanKind::HostOp && !span.attributes.contains_key("openoxide.transport") {
                continue;
            }
            self.seq += 1;
            touched.insert(span.trace_id.clone());
            let entry = self.traces.entry(span.trace_id.clone()).or_insert_with(|| Entry {
                spans: Vec::new(),
                bytes: 0,
                category: Category::Other,
                updated: 0,
            });
            entry.updated = self.seq;
            if entry.spans.len() < MAX_SPANS_PER_TRACE {
                entry.bytes += span.size();
                entry.spans.push((self.seq, span));
            }
        }
        for id in touched {
            if let Some(entry) = self.traces.get_mut(&id) {
                entry.category = entry.categorize();
            }
        }
        for category in [Category::Request, Category::Job, Category::Tick, Category::Other] {
            self.evict(category);
        }
    }

    fn ignore(&mut self, trace_id: String) {
        self.traces.remove(&trace_id);
        if self.ignored.insert(trace_id.clone()) {
            self.ignored_order.push_back(trace_id);
        }
        while self.ignored_order.len() > MAX_IGNORED {
            if let Some(oldest) = self.ignored_order.pop_front() {
                self.ignored.remove(&oldest);
            }
        }
    }

    /// Drops the traces of one category that changed longest ago until it fits its quota.
    fn evict(&mut self, category: Category) {
        let quota = self.limits.of(category);
        let mut held: Vec<(u64, usize, &String)> = self
            .traces
            .iter()
            .filter(|(_, entry)| entry.category == category)
            .map(|(id, entry)| (entry.updated, entry.bytes, id))
            .collect();
        let (mut count, mut bytes) = (held.len(), held.iter().map(|(_, bytes, _)| bytes).sum::<usize>());
        if count <= quota.traces && bytes <= quota.bytes {
            return;
        }
        held.sort_unstable();
        let mut dropped = Vec::new();
        for (_, size, id) in held {
            if count <= quota.traces && bytes <= quota.bytes {
                break;
            }
            count -= 1;
            bytes -= size;
            dropped.push(id.clone());
        }
        for id in dropped {
            self.traces.remove(&id);
        }
    }

    pub fn feed(&self, epoch: u64, after: u64) -> Feed {
        let after = if epoch == self.epoch { after } else { 0 };
        let mut traces = Vec::new();
        let mut spans: Vec<(u64, &Span)> = Vec::new();
        for (id, entry) in self.traces.iter().filter(|(_, entry)| entry.updated > after) {
            traces.push(entry.summary(id));
            spans.extend(
                entry
                    .spans
                    .iter()
                    .filter(|(seq, span)| *seq > after && span.kind.is_notable())
                    .map(|(seq, span)| (*seq, span)),
            );
        }
        spans.sort_unstable_by_key(|(seq, _)| *seq);
        let skipped = spans.len().saturating_sub(MAX_FEED_SPANS);
        Feed {
            epoch: self.epoch,
            cursor: self.seq,
            ids: self.traces.keys().cloned().collect(),
            traces,
            spans: spans.into_iter().skip(skipped).map(|(_, span)| span.clone()).collect(),
        }
    }

    /// A trace's spans, earliest first.
    pub fn trace(&self, id: &str) -> Option<Vec<Span>> {
        let mut spans: Vec<Span> = self
            .traces
            .get(id)?
            .spans
            .iter()
            .map(|(_, span)| span.clone())
            .collect();
        spans.sort_by_key(|span| span.start_us);
        Some(spans)
    }

    pub fn len(&self) -> usize {
        self.traces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.traces.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.traces.values().map(|entry| entry.bytes).sum()
    }

    pub fn clear(&mut self) {
        self.traces.clear();
        self.epoch += 1;
    }
}

/// Reading and clearing the buffer. A probe is a `POST`, and is worth seeing.
/// The subscriber-count lookup made for the Pub/Sub tab, which arrives as a trace of its own.
fn is_own_lookup(span: &Span) -> bool {
    span.kind == SpanKind::Http
        && span
            .attributes
            .get("url.full")
            .is_some_and(|url| url.contains("/channels") && url.contains("auth_signature="))
}

fn is_own_poll(span: &Span) -> bool {
    span.kind == SpanKind::Request
        && span
            .attributes
            .get("http.request.method")
            .is_none_or(|method| method != "POST")
        && span
            .attributes
            .get("http.route")
            .is_some_and(|route| route.starts_with(OWN_ROUTE))
}
