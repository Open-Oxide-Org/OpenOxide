//! Which transport carried each operation on a server: one `host_op` log line per operation, and a
//! count of wire calls per request or job, which shows one host task apart from many calls.
//!
//! A line never carries arguments, scripts, input or error text, which can hold secrets.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use agent_proto::message::StreamKind;
pub use agent_proto::trace::{Outcome, Transport};
use agent_proto::trace::{TARGET, program_name, short_id};
use agent_proto::transport::LinkPath;
use laravel::context::Context;

/// What an operation was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Call(StreamKind),
    Task(&'static str),
    /// A whole deployment, summed.
    Deploy,
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call(kind) => write!(f, "{kind:?}"),
            Self::Task(name) => f.write_str(name),
            Self::Deploy => f.write_str("Deploy"),
        }
    }
}

/// Why an operation did not go as one task to the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    PinnedSsh,
    AgentOffline,
    NoLinkHere,
    HostTooOld,
    /// A host binary too large to push through a relay.
    RelayUpload,
    UploadFailed,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PinnedSsh => "pinned_ssh",
            Self::AgentOffline => "agent_offline",
            Self::NoLinkHere => "no_link_here",
            Self::HostTooOld => "host_too_old",
            Self::RelayUpload => "relay_upload",
            Self::UploadFailed => "upload_failed",
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::PinnedSsh => "the server is set to SSH",
            Self::AgentOffline => "the agent is offline",
            Self::NoLinkHere => "this process holds no agent link",
            Self::HostTooOld => "the agent cannot take these tasks",
            Self::RelayUpload => "the agent link is relayed",
            Self::UploadFailed => "the upload over the agent link failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    Direct,
    Relay,
}

impl PathKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relay => "relay",
        }
    }
}

/// The server an operation ran on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostRef {
    pub server_id: u64,
}

/// Wire calls made so far by one request or job.
#[derive(Debug, Default)]
pub struct Tally([AtomicU64; 4]);

impl Tally {
    fn add(&self, transport: Transport) {
        self.0[transport as usize].fetch_add(1, Ordering::Relaxed);
    }

    fn counts(&self) -> Counts {
        Counts(std::array::from_fn(|index| self.0[index].load(Ordering::Relaxed)))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts([u64; 4]);

impl Counts {
    pub fn get(self, transport: Transport) -> u64 {
        self.0[transport as usize]
    }

    pub fn total(self) -> u64 {
        self.0.iter().sum()
    }

    pub fn since(self, earlier: Self) -> Self {
        Self(std::array::from_fn(|index| {
            self.0[index].saturating_sub(earlier.0[index])
        }))
    }

    /// The transport that says most about how the work went: any step-by-step one over a task.
    pub fn dominant(self) -> Option<Transport> {
        [
            Transport::Mailbox,
            Transport::SshFallback,
            Transport::AgentRpc,
            Transport::AgentTask,
        ]
        .into_iter()
        .find(|transport| self.get(*transport) > 0)
    }
}

#[laravel::once]
async fn memo() -> Arc<Tally> {
    Arc::default()
}

/// The tally of this request or job; `None` outside the application.
pub async fn tally() -> Option<Arc<Tally>> {
    match Context::current() {
        Some(_) => Some(memo().await),
        None => None,
    }
}

pub async fn counts() -> Counts {
    tally().await.map(|tally| tally.counts()).unwrap_or_default()
}

/// One operation, logged when it is finished or, as cancelled, when it is dropped.
pub struct Trace {
    op: Op,
    /// `None` for an operation whose transport is read from the calls it made.
    transport: Option<Transport>,
    since: Option<(Arc<Tally>, Counts)>,
    host: Option<HostRef>,
    call: Option<String>,
    program: Option<String>,
    path: Option<(PathKind, Duration)>,
    reason: Option<Reason>,
    exit: Option<i32>,
    outcome: Outcome,
    started: Instant,
    /// Open as long as the operation, for the dev inspector's waterfall.
    #[cfg(feature = "devtools")]
    span: tracing::Span,
}

impl Trace {
    fn new(op: Op, host: Option<HostRef>) -> Self {
        Self {
            op,
            transport: None,
            since: None,
            host,
            call: None,
            program: None,
            path: None,
            reason: None,
            exit: None,
            outcome: Outcome::Cancelled,
            started: Instant::now(),
            #[cfg(feature = "devtools")]
            span: span(op),
        }
    }

    /// The span that work done as part of this operation belongs under.
    #[cfg(feature = "devtools")]
    pub fn span(&self) -> tracing::Span {
        self.span.clone()
    }

    /// One wire call, which is counted.
    pub async fn wire(transport: Transport, op: Op, host: HostRef) -> Self {
        Self::counted(tally().await.as_deref(), transport, op, host)
    }

    /// [`wire`](Self::wire) for a caller that cannot wait and already holds the tally.
    pub fn counted(tally: Option<&Tally>, transport: Transport, op: Op, host: HostRef) -> Self {
        if let Some(tally) = tally {
            tally.add(transport);
        }
        let mut trace = Self::new(op, Some(host));
        trace.transport = Some(transport);
        trace
    }

    /// Work made of other calls, which are counted from here on.
    pub async fn measured(op: Op, host: Option<HostRef>) -> Self {
        let mut trace = Self::new(op, host);
        trace.since = tally().await.map(|tally| {
            let counts = tally.counts();
            (tally, counts)
        });
        trace
    }

    /// Counts from `before` rather than from now.
    pub fn counting_from(mut self, before: Counts, started: Instant) -> Self {
        if let Some((_, counts)) = &mut self.since {
            *counts = before;
        }
        self.started = started;
        self
    }

    pub fn set_call(&mut self, command_id: &str) {
        self.call = Some(short_id(command_id).to_string());
    }

    pub fn set_program(&mut self, program: &str) {
        self.program = program_name(program).map(str::to_string);
    }

    pub fn set_path(&mut self, path: Option<(LinkPath, Duration)>) {
        self.path = path.map(|(path, rtt)| {
            let kind = match path {
                LinkPath::Direct(_) => PathKind::Direct,
                LinkPath::Relay(_) => PathKind::Relay,
            };
            (kind, rtt)
        });
    }

    pub fn set_reason(&mut self, reason: Reason) {
        self.reason = Some(reason);
    }

    pub fn finish(mut self, outcome: Outcome) {
        self.outcome = outcome;
    }

    pub fn exited(mut self, code: i32) {
        self.exit = (code != 0).then_some(code);
        self.outcome = Outcome::Ok;
    }

    fn made(&self) -> Counts {
        match &self.since {
            Some((tally, before)) => tally.counts().since(*before),
            None => Counts::default(),
        }
    }

    /// The deployment log's line about the calls this operation made.
    pub fn summary(&self) -> String {
        let made = self.made();
        let kinds = [
            (Transport::AgentTask, "host task"),
            (Transport::AgentRpc, "agent call"),
            (Transport::SshFallback, "SSH call"),
            (Transport::Mailbox, "mailbox call"),
        ];
        let calls: Vec<String> = kinds
            .into_iter()
            .filter_map(|(transport, noun)| match made.get(transport) {
                0 => None,
                1 => Some(format!("1 {noun}")),
                count => Some(format!("{count} {noun}s")),
            })
            .collect();
        let mut parts = vec![match calls.is_empty() {
            true => "no server calls".to_string(),
            false => calls.join(", "),
        }];
        let over_agent = made.get(Transport::AgentTask) + made.get(Transport::AgentRpc) > 0;
        if let Some((kind, rtt)) = self.path.filter(|_| over_agent) {
            let kind = match kind {
                PathKind::Direct => "Direct",
                PathKind::Relay => "Relay",
            };
            parts.push(format!("{kind} {} ms", rtt.as_millis()));
        }
        let fell_back = made.get(Transport::SshFallback) + made.get(Transport::Mailbox) > 0;
        if let Some(reason) = self.reason.filter(|_| fell_back) {
            parts.push(reason.describe().to_string());
        }
        parts.push(format!("{:.1} s", self.started.elapsed().as_secs_f64()));
        format!("Transport: {}", parts.join(" · "))
    }

    fn emit(&self) {
        let made = self.made();
        let (transport, calls) = match self.transport {
            Some(transport) => (transport, 1),
            None => match made.dominant() {
                Some(transport) => (transport, made.total()),
                // Nothing went to a server.
                None => return,
            },
        };
        let over_agent = matches!(transport, Transport::AgentTask | Transport::AgentRpc);
        let path = self.path.filter(|_| over_agent);
        let line = Line {
            transport,
            op: self.op.to_string(),
            call: self.call.clone(),
            server_id: self.host.map(|host| host.server_id),
            calls,
            ms: millis(self.started.elapsed()),
            outcome: self.outcome,
            path: path.map(|(kind, _)| kind),
            rtt_ms: path.map(|(_, rtt)| millis(rtt)),
            // A linked deployment makes plain calls beside its tasks, which needs no excuse.
            reason: self.reason.filter(|_| match self.op {
                Op::Deploy => matches!(transport, Transport::SshFallback | Transport::Mailbox),
                _ => transport != Transport::AgentTask,
            }),
            exit: self.exit,
        };
        line.log(self.op, self.program.as_deref(), made);
        #[cfg(feature = "devtools")]
        line.record(&self.span);
    }
}

impl Drop for Trace {
    fn drop(&mut self) {
        self.emit();
    }
}

/// A debug span, so production's `info` level leaves it off and its fields stay out of log lines.
#[cfg(feature = "devtools")]
fn span(op: Op) -> tracing::Span {
    use tracing::field::Empty;

    // The deployment job's own span already covers a whole deployment.
    if op == Op::Deploy {
        return tracing::Span::none();
    }
    tracing::debug_span!(
        target: TARGET,
        "host_op",
        otel.name = %op,
        otel.kind = "client",
        otel.status_code = Empty,
        openoxide.op = %op,
        openoxide.transport = Empty,
        openoxide.calls = Empty,
        openoxide.outcome = Empty,
        openoxide.path = Empty,
        openoxide.rtt_ms = Empty,
        openoxide.reason = Empty,
        openoxide.call = Empty,
        openoxide.server_id = Empty,
        openoxide.exit = Empty,
    )
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

struct Line {
    transport: Transport,
    op: String,
    call: Option<String>,
    server_id: Option<u64>,
    calls: u64,
    ms: u64,
    outcome: Outcome,
    path: Option<PathKind>,
    rtt_ms: Option<u64>,
    reason: Option<Reason>,
    exit: Option<i32>,
}

impl Line {
    fn log(&self, op: Op, program: Option<&str>, made: Counts) {
        let by_transport = (op == Op::Deploy).then(|| {
            Transport::ALL
                .map(|t| format!("{}={}", t.as_str(), made.get(t)))
                .join(" ")
        });
        macro_rules! line {
            ($level:ident) => {
                tracing::$level!(
                    target: TARGET,
                    transport = self.transport.as_str(),
                    op = self.op.as_str(),
                    call = self.call.as_deref(),
                    server_id = self.server_id,
                    calls = self.calls,
                    ms = self.ms,
                    outcome = self.outcome.as_str(),
                    path = self.path.map(PathKind::as_str),
                    rtt_ms = self.rtt_ms,
                    reason = self.reason.map(Reason::as_str),
                    program,
                    exit = self.exit,
                    by_transport = by_transport.as_deref(),
                )
            };
        }
        // Pages poll with single calls, which would flood production.
        match op {
            Op::Call(_) => line!(debug),
            Op::Task(_) | Op::Deploy => line!(info),
        }
    }

    /// The log line's fields on the operation's span.
    #[cfg(feature = "devtools")]
    fn record(&self, span: &tracing::Span) {
        span.record("openoxide.transport", self.transport.as_str());
        span.record("openoxide.calls", self.calls);
        span.record("openoxide.outcome", self.outcome.as_str());
        span.record("openoxide.path", self.path.map(PathKind::as_str));
        span.record("openoxide.rtt_ms", self.rtt_ms);
        span.record("openoxide.reason", self.reason.map(Reason::as_str));
        span.record("openoxide.call", self.call.as_deref());
        span.record("openoxide.server_id", self.server_id);
        span.record("openoxide.exit", self.exit);
        if self.outcome == Outcome::Err {
            span.record("otel.status_code", "ERROR");
        }
    }
}
