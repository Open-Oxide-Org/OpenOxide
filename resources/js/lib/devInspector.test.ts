import { describe, expect, it } from 'vite-plus/test';
import {
    attributeLanguage,
    durationTone,
    emptyBuffer,
    filterHostSpans,
    hitRate,
    hostSummaries,
    jobPaths,
    jobRuns,
    mergeFeed,
    prettyJson,
    repeated,
    rulerStep,
    type Span,
    spanLabel,
    splitJobPath,
    splitName,
    sqlLines,
    timeRange,
    type TraceSummary,
    waterfall,
} from './devInspector';

const span = (spanId: string, over: Partial<Span> = {}): Span => ({
    traceId: 't',
    spanId,
    parentId: null,
    name: spanId,
    kind: 'db',
    startUs: 0,
    durationUs: 10,
    error: false,
    attributes: {},
    ...over,
});

const summary = (id: string) => ({ id, name: id }) as TraceSummary;

describe('mergeFeed', () => {
    it('adds changes, drops evicted traces and starts over on a new epoch', () => {
        const first = mergeFeed(emptyBuffer(), {
            epoch: 1,
            cursor: 2,
            ids: ['a', 'b'],
            traces: [summary('a'), summary('b')],
            spans: [span('one')],
        });
        const next = mergeFeed(first, { epoch: 1, cursor: 3, ids: ['b'], traces: [], spans: [span('two')] });
        expect([...next.traces.keys()]).toEqual(['b']);
        expect(next.spans.db?.map((s) => s.spanId)).toEqual(['one', 'two']);

        const cleared = mergeFeed(next, { epoch: 2, cursor: 3, ids: [], traces: [], spans: [] });
        expect(cleared.traces.size).toBe(0);
        expect(cleared.spans.db).toBeUndefined();
    });
});

describe('waterfall', () => {
    it('nests children under their parent and keeps orphans', () => {
        const rows = waterfall([
            span('child', { parentId: 'root', startUs: 50, durationUs: 25 }),
            span('root', { durationUs: 100 }),
            span('orphan', { parentId: 'gone', startUs: 80 }),
        ]);
        expect(rows.map((row) => [row.span.spanId, row.depth])).toEqual([
            ['root', 0],
            ['child', 1],
            ['orphan', 0],
        ]);
        expect(rows[1].left).toBe(50);
        expect(rows[1].width).toBe(25);
    });

    it('runs a connector on only while a later sibling follows', () => {
        const rows = waterfall([
            span('root', { durationUs: 100 }),
            span('first', { parentId: 'root', startUs: 10 }),
            span('nested', { parentId: 'first', startUs: 11 }),
            span('last', { parentId: 'root', startUs: 30 }),
        ]);
        expect(rows.map((row) => [row.span.spanId, row.guides, row.hasChildren])).toEqual([
            ['root', [], true],
            ['first', [true], true],
            ['nested', [true, false], false],
            ['last', [false], false],
        ]);
        expect(rows[3].offsetUs).toBe(30);
    });
});

describe('rulerStep', () => {
    it('picks a round interval giving at most five', () => {
        expect(rulerStep(8200)).toBe(2000);
        expect(rulerStep(2_515_193)).toBe(1_000_000);
        expect(rulerStep(40)).toBe(10);
        expect(rulerStep(1)).toBe(1);
    });
});

describe('spanLabel', () => {
    it('names what a call, a cache read and a broadcast acted on', () => {
        const url = 'http://127.0.0.1:8080/events?auth_key=secret';
        expect(spanLabel(span('POST', { kind: 'http', attributes: { 'url.full': url } }))).toEqual({
            verb: 'POST',
            rest: '127.0.0.1:8080/events',
        });
        expect(spanLabel(span('cache.get', { kind: 'cache', attributes: { 'cache.key': 'k' } }))).toEqual({
            verb: 'CACHE GET',
            rest: 'k',
        });
        const event = { 'openoxide.event': 'dashboard.invalidated' };
        expect(spanLabel(span('reverb.publish', { kind: 'reverb', attributes: event })).rest).toBe(
            'dashboard.invalidated',
        );
        expect(spanLabel(span('SELECT users'))).toEqual({ verb: 'SELECT', rest: 'users' });
    });
});

describe('sqlLines', () => {
    it('breaks before outer clauses only', () => {
        expect(sqlLines('select * from `a` left join b on x = y where id in (select id from c) limit ?')).toBe(
            'select *\nfrom `a`\nleft join b on x = y\nwhere id in (select id from c)\nlimit ?',
        );
        expect(sqlLines("delete from a where name = 'sent from home'")).toBe(
            "delete from a\nwhere name = 'sent from home'",
        );
    });
});

describe('data summaries', () => {
    it('groups repeated statements and measures the cache hit rate', () => {
        const query = (id: string) => span(id, { attributes: { 'db.query.text': 'select ?' } });
        expect(repeated([query('a'), query('b'), span('c')])).toEqual([{ sql: 'select ?', count: 2, totalUs: 20 }]);
        const read = (hit: string) => span(hit, { kind: 'cache', attributes: { 'cache.hit': hit } });
        expect(hitRate([read('true'), read('false')])).toBe(50);
        expect(hitRate([])).toBeNull();
    });

    it('filters host operations by transport and outcome', () => {
        const failed = span('a', { attributes: { 'openoxide.transport': 'mailbox', 'openoxide.outcome': 'err' } });
        const fine = span('b', { attributes: { 'openoxide.transport': 'agent_task', 'openoxide.outcome': 'ok' } });
        expect(filterHostSpans([failed, fine], 'errors')).toEqual([failed]);
        expect(filterHostSpans([failed, fine], 'agent_task')).toEqual([fine]);
    });
});

describe('attributeLanguage', () => {
    it('picks a language only for queries and structured values', () => {
        expect(attributeLanguage('db.query.text', 'select 1')).toBe('sql');
        expect(attributeLanguage('openoxide.bytes', '42')).toBe('json');
        expect(attributeLanguage('http.route', '/dev/{id}')).toBeNull();
    });
});

describe('splitName', () => {
    it('sets a method or statement apart from what it acts on', () => {
        expect(splitName('GET /servers/{id}')).toEqual({ verb: 'GET', rest: '/servers/{id}' });
        expect(splitName('SELECT agent_commands')).toEqual({ verb: 'SELECT', rest: 'agent_commands' });
        expect(splitName('SyncSwarm')).toEqual({ verb: null, rest: 'SyncSwarm' });
    });
});

describe('timeRange', () => {
    it('reaches from the first start to the last end', () => {
        const spans = [span('a', { startUs: 10, durationUs: 5 }), span('b', { startUs: 12, durationUs: 20 })];
        expect(timeRange(spans)).toEqual({ start: 10, total: 22 });
    });
});

describe('prettyJson', () => {
    it('spreads documents and leaves the rest alone', () => {
        expect(prettyJson('{"a":1}')).toBe('{\n  "a": 1\n}');
        expect(prettyJson('12345678901234567890')).toBe('12345678901234567890');
        expect(prettyJson('{not json}')).toBe('{not json}');
    });
});

describe('hostSummaries', () => {
    it('lists each trace’s servers and transports once', () => {
        const op = (spanId: string, traceId: string, server: string, transport: string) =>
            span(spanId, {
                traceId,
                kind: 'host_op',
                attributes: { 'openoxide.server_id': server, 'openoxide.transport': transport },
            });
        const hosts = hostSummaries([
            op('1', 'a', '2', 'agent_rpc'),
            op('2', 'a', '2', 'agent_rpc'),
            op('3', 'a', '3', 'ssh_fallback'),
            op('4', 'b', '3', 'mailbox'),
        ]);
        expect(hosts.get('a')).toEqual({ serverIds: ['2', '3'], transports: ['agent_rpc', 'ssh_fallback'] });
        expect(hosts.get('b')).toEqual({ serverIds: ['3'], transports: ['mailbox'] });
    });
});

describe('durationTone', () => {
    it('warms at half a second and reddens at two', () => {
        expect(durationTone(499_999)).toBeUndefined();
        expect(durationTone(500_000)).toContain('amber');
        expect(durationTone(2_000_000)).toContain('rose');
    });
});

describe('job runs', () => {
    const run = (spanId: string, job: string, id: string, startUs = 0) =>
        span(spanId, { kind: 'job', startUs, attributes: { job, 'messaging.message.id': id } });

    it('splits a path into module and type', () => {
        expect(splitJobPath('app::jobs::agent::UpdateAgent')).toEqual({
            module: 'app::jobs::agent',
            name: 'UpdateAgent',
        });
        expect(splitJobPath('DevProbe')).toEqual({ module: '', name: 'DevProbe' });
    });

    it('names a path only when one job has that name', () => {
        const paths = jobPaths([
            run('a', 'app::jobs::Sync', '1'),
            run('b', 'app::jobs::Clash', '2'),
            run('c', 'app::other::Clash', '3'),
            run('d', 'app::jobs::Clash', '4'),
        ]);
        expect([...paths]).toEqual([['Sync', 'app::jobs::Sync']]);
    });

    it('finds the attempts of one job in order', () => {
        const spans = [run('late', 'J', '1', 20), run('other', 'J', '2', 5), run('early', 'J', '1', 10)];
        expect(jobRuns(spans, '1').map((found) => found.spanId)).toEqual(['early', 'late']);
    });
});
