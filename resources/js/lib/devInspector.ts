/** Development only: the shapes `/dev/inspector` answers with, and how the page reads them. */

export type SpanKind =
    | 'request'
    | 'job'
    | 'command'
    | 'schedule'
    | 'tick'
    | 'workflow'
    | 'db'
    | 'cache'
    | 'http'
    | 'reverb'
    | 'host_op'
    | 'other';

export interface Span {
    traceId: string;
    spanId: string;
    parentId: string | null;
    name: string;
    kind: SpanKind;
    startUs: number;
    durationUs: number;
    error: boolean;
    attributes: Record<string, string>;
}

export interface TraceSummary {
    id: string;
    name: string;
    kind: SpanKind;
    status: string | null;
    outcome: string | null;
    startUs: number;
    durationUs: number;
    spans: number;
    queries: number;
    hostCalls: number;
    error: boolean;
    complete: boolean;
}

export interface Feed {
    epoch: number;
    cursor: number;
    ids: string[];
    traces: TraceSummary[];
    spans: Span[];
}

export interface Buffer {
    epoch: number;
    cursor: number;
    traces: Map<string, TraceSummary>;
    /** Notable spans by kind, oldest first. */
    spans: Partial<Record<SpanKind, Span[]>>;
}

export const SPAN_LIMIT = 500;

export const emptyBuffer = (): Buffer => ({ epoch: 0, cursor: 0, traces: new Map(), spans: {} });

/** A new epoch means the server's buffer was cleared or restarted, so nothing held still counts. */
export function mergeFeed(buffer: Buffer, feed: Feed): Buffer {
    const base = feed.epoch === buffer.epoch ? buffer : emptyBuffer();
    const live = new Set(feed.ids);
    const traces = new Map([...base.traces].filter(([id]) => live.has(id)));
    for (const trace of feed.traces) traces.set(trace.id, trace);
    const spans = { ...base.spans };
    for (const span of feed.spans) {
        spans[span.kind] = [...(spans[span.kind] ?? []), span].slice(-SPAN_LIMIT);
    }
    return { epoch: feed.epoch, cursor: feed.cursor, traces, spans };
}

export interface Row {
    span: Span;
    depth: number;
    /** For each level above, outermost first: whether its connector runs on past this row. */
    guides: boolean[];
    hasChildren: boolean;
    /** Microseconds after the trace began. */
    offsetUs: number;
    /** Percent of the trace's duration. */
    left: number;
    width: number;
}

/** When the first span began, and how long until the last ended. */
export function timeRange(spans: Span[]): { start: number; total: number } {
    if (spans.length === 0) return { start: 0, total: 1 };
    const start = Math.min(...spans.map((span) => span.startUs));
    return { start, total: Math.max(...spans.map((span) => span.startUs + span.durationUs)) - start || 1 };
}

/** Each span under its parent, in start order. A span whose parent has not arrived starts a row of its own. */
export function waterfall(spans: Span[]): Row[] {
    if (spans.length === 0) return [];
    const { start, total } = timeRange(spans);
    const known = new Set(spans.map((span) => span.spanId));
    const children = new Map<string | null, Span[]>();
    for (const span of [...spans].sort((a, b) => a.startUs - b.startUs)) {
        const parent = span.parentId && known.has(span.parentId) ? span.parentId : null;
        children.set(parent, [...(children.get(parent) ?? []), span]);
    }
    const rows: Row[] = [];
    const visit = (parent: string | null, above: boolean[]) => {
        const siblings = children.get(parent) ?? [];
        for (const [index, span] of siblings.entries()) {
            const offsetUs = span.startUs - start;
            const left = (offsetUs / total) * 100;
            const guides = parent === null ? [] : [...above, index < siblings.length - 1];
            rows.push({
                span,
                depth: guides.length,
                guides,
                hasChildren: children.has(span.spanId),
                offsetUs,
                left,
                width: Math.min(100 - left, (span.durationUs / total) * 100),
            });
            visit(span.spanId, guides);
        }
    };
    visit(null, []);
    return rows;
}

/** The round interval (1, 2 or 5 of a power of ten) that splits a duration into at most five. */
export function rulerStep(totalUs: number): number {
    const least = Math.max(1, totalUs / 5);
    const power = 10 ** Math.floor(Math.log10(least));
    return ([1, 2, 5].find((multiple) => multiple * power >= least) ?? 10) * power;
}

export function formatUs(us: number): string {
    if (us < 1000) return `${us} µs`;
    if (us < 1_000_000) return `${(us / 1000).toFixed(us < 10_000 ? 1 : 0)} ms`;
    return `${(us / 1_000_000).toFixed(1)} s`;
}

/** Heat for a slow duration; nothing below half a second. */
export function durationTone(us: number): string | undefined {
    if (us >= 2_000_000) return 'text-rose-600 dark:text-rose-400';
    return us >= 500_000 ? 'text-amber-600 dark:text-amber-400' : undefined;
}

export function formatBytes(bytes: number): string {
    return bytes < 1024 ? `${bytes} B` : `${(bytes / 1024).toFixed(1)} kB`;
}

export const clock = (us: number) => new Date(us / 1000).toLocaleTimeString();

export const slowest = (spans: Span[], count = 25) =>
    [...spans].sort((a, b) => b.durationUs - a.durationUs).slice(0, count);

export interface Repeated {
    sql: string;
    count: number;
    totalUs: number;
}

/** The statements run more than once, most often first. */
export function repeated(spans: Span[], count = 10): Repeated[] {
    const groups = new Map<string, Repeated>();
    for (const span of spans) {
        const sql = span.attributes['db.query.text'];
        if (!sql) continue;
        const group = groups.get(sql) ?? { sql, count: 0, totalUs: 0 };
        groups.set(sql, { sql, count: group.count + 1, totalUs: group.totalUs + span.durationUs });
    }
    return [...groups.values()]
        .filter((group) => group.count > 1)
        .sort((a, b) => b.count - a.count)
        .slice(0, count);
}

/** Percent of reads that found their key; `null` when nothing was read. */
export function hitRate(spans: Span[]): number | null {
    const reads = spans.filter((span) => span.attributes['cache.hit'] !== undefined);
    if (reads.length === 0) return null;
    return Math.round((reads.filter((span) => span.attributes['cache.hit'] === 'true').length / reads.length) * 100);
}

export const HOST_FILTERS = ['all', 'agent_task', 'agent_rpc', 'mailbox', 'ssh_fallback', 'errors'] as const;
export type HostFilter = (typeof HOST_FILTERS)[number];

export function filterHostSpans(spans: Span[], filter: HostFilter): Span[] {
    if (filter === 'all') return spans;
    if (filter === 'errors') return spans.filter((span) => span.attributes['openoxide.outcome'] === 'err');
    return spans.filter((span) => span.attributes['openoxide.transport'] === filter);
}

export interface HostSummary {
    /** In the order first used. */
    serverIds: string[];
    transports: string[];
}

/** Which servers each trace reached and how, from the host operations the feed still holds. */
export function hostSummaries(spans: Span[]): Map<string, HostSummary> {
    const summaries = new Map<string, HostSummary>();
    for (const { traceId, attributes } of spans) {
        const summary = summaries.get(traceId) ?? { serverIds: [], transports: [] };
        const server = attributes['openoxide.server_id'];
        const transport = attributes['openoxide.transport'];
        if (server && !summary.serverIds.includes(server)) summary.serverIds.push(server);
        if (transport && !summary.transports.includes(transport)) summary.transports.push(transport);
        summaries.set(traceId, summary);
    }
    return summaries;
}

/** The language of a span attribute's value, if it is one worth colouring. */
export function attributeLanguage(key: string, value: string): 'sql' | 'json' | null {
    if (key === 'db.query.text') return 'sql';
    // Lone numbers, booleans and containers; anything else stays plain text.
    return /^(-?\d+(\.\d+)?|true|false|null|\{.*\}|\[.*\])$/s.test(value) ? 'json' : null;
}

/** `GET /servers` and `SELECT users` as verb and rest; any other name is all rest. */
export function splitName(name: string): { verb: string | null; rest: string } {
    const match = /^([A-Z]{3,7}) (.+)$/s.exec(name);
    if (!match) return { verb: null, rest: name };
    return { verb: match[1], rest: match[2] === '(no route)' ? 'unmatched route' : match[2] };
}

/** Host and path of a URL. Its query may carry signatures. */
export function urlTarget(url: string): string {
    if (!URL.canParse(url)) return url;
    const { host, pathname } = new URL(url);
    return `${host}${pathname}`;
}

/** What a span did and to what, read from its attributes where its name leaves that out. */
export function spanLabel({ name, kind, attributes }: Span): { verb: string | null; rest: string } {
    if (kind === 'http') return { verb: name, rest: urlTarget(attributes['url.full'] ?? 'outgoing request') };
    if (kind === 'cache' && attributes['cache.key']) {
        return { verb: name.replace('.', ' ').toUpperCase(), rest: attributes['cache.key'] };
    }
    if (kind === 'reverb') return { verb: null, rest: attributes['openoxide.event'] ?? name };
    return splitName(name);
}

const SQL_CLAUSES =
    /'(?:[^']|'')*'|"[^"]*"|`[^`]*`|[()]|(?<!\b(?:delete|left|right|full|inner|cross|outer))\s+(?=(?:from|where|(?:(?:left|right|full|inner|cross)\s+(?:outer\s+)?)?join|group\s+by|having|order\s+by|limit|values|set|returning|union|on\s+conflict)\b)/gi;

/** A one-line statement with each outer clause on its own line; quoted text and subqueries are left alone. */
export function sqlLines(sql: string): string {
    let depth = 0;
    return sql.replace(SQL_CLAUSES, (match) => {
        if (match === '(') depth++;
        if (match === ')') depth--;
        return /^\s/.test(match) && depth === 0 ? '\n' : match;
    });
}

/** An object or list spread over lines; anything that does not parse is left as it was. */
export function prettyJson(value: string): string {
    try {
        const parsed: unknown = JSON.parse(value);
        return typeof parsed === 'object' && parsed !== null ? JSON.stringify(parsed, null, 2) : value;
    } catch {
        return value;
    }
}

/** `app::jobs::agent::UpdateAgent` as its module and type; `module` is empty for a bare type. */
export function splitJobPath(path: string): { module: string; name: string } {
    const at = path.lastIndexOf('::');
    return at < 0 ? { module: '', name: path } : { module: path.slice(0, at), name: path.slice(at + 2) };
}

/** Full paths by short job name, from the runs still held; a name two jobs share is left out. */
export function jobPaths(spans: Span[]): Map<string, string> {
    const paths = new Map<string, string>();
    const shared = new Set<string>();
    for (const { attributes } of spans) {
        const path = attributes.job;
        if (!path) continue;
        const { name } = splitJobPath(path);
        if (paths.has(name) && paths.get(name) !== path) shared.add(name);
        paths.set(name, path);
    }
    for (const name of shared) paths.delete(name);
    return paths;
}

/** The runs of one job still held, first attempt first. */
export const jobRuns = (spans: Span[], id: string) =>
    spans.filter((span) => span.attributes['messaging.message.id'] === id).sort((a, b) => a.startUs - b.startUs);
