// Temporary demo data behind the Queries "Sample data" toggle.
import type { QueryEntry, View } from './DatabaseQueries';
import type { DatabaseEngine } from './types';

type Sample = Partial<QueryEntry> & { query: string; secondsAgo?: number };

interface SampleAnswer {
    notice: string;
    entries: Sample[];
}

const app = { user: 'app', database: 'app_production' };

/** Query, calls, mean ms, max ms, rows. */
const POSTGRES_TOP: [string, number, number, number, number][] = [
    [
        'SELECT o.id, o.total_cents, c.email FROM orders o JOIN customers c ON c.id = o.customer_id WHERE o.status = $1 ORDER BY o.created_at DESC LIMIT $2',
        48_213,
        184.6,
        2_940,
        1_205_325,
    ],
    [
        "SELECT date_trunc($1, created_at) AS day, count(*), sum(total_cents) FROM orders WHERE created_at >= now() - interval '?' GROUP BY day ORDER BY day",
        1_284,
        2_310.4,
        8_725,
        38_520,
    ],
    ['UPDATE inventory SET reserved = reserved + $1, updated_at = now() WHERE sku = $2', 312_884, 6.82, 4_120, 312_884],
    ['SELECT * FROM sessions WHERE token = $1 AND expires_at > now()', 2_904_551, 0.41, 92, 2_871_003],
    [
        'INSERT INTO audit_events (actor_id, action, payload, created_at) VALUES ($1, $2, $3, now())',
        905_112,
        1.17,
        640,
        905_112,
    ],
    ['DELETE FROM jobs WHERE id = $1', 77_430, 3.05, 210, 77_430],
    ['CREATE INDEX CONCURRENTLY orders_status_index ON orders (status, created_at)', 1, 48_250, 48_250, 0],
];

const POSTGRES: Record<View, SampleAnswer> = {
    active: {
        notice: '',
        entries: [
            {
                ...app,
                query: "SELECT date_trunc($1, created_at) AS day, count(*), sum(total_cents) FROM orders WHERE created_at >= now() - interval '?' GROUP BY day ORDER BY day",
                duration_ms: 74_300,
                state: 'active · IO: DataFileRead',
                user: 'reporting',
                database: 'app_production',
                secondsAgo: 74,
            },
            {
                ...app,
                query: 'UPDATE inventory SET reserved = reserved + $1, updated_at = now() WHERE sku = $2',
                duration_ms: 8_420,
                state: 'active · Lock: transactionid',
                secondsAgo: 8,
            },
            {
                ...app,
                query: 'SELECT * FROM orders WHERE id = $1 FOR UPDATE',
                duration_ms: 5_910,
                state: 'idle in transaction · Client: ClientRead',
                secondsAgo: 6,
            },
            {
                query: 'COPY public.audit_events (id, actor_id, action, payload, created_at) TO stdout',
                duration_ms: 2_150,
                state: 'active · Client: ClientWrite',
                user: 'backup',
                database: 'app_production',
                secondsAgo: 2,
            },
            {
                ...app,
                query: 'SELECT o.id, o.total_cents, c.email FROM orders o JOIN customers c ON c.id = o.customer_id WHERE o.status = $1 ORDER BY o.created_at DESC LIMIT $2',
                duration_ms: 186,
                state: 'active',
                secondsAgo: 0,
            },
        ],
    },
    top: {
        notice: '',
        entries: POSTGRES_TOP.map(([query, calls, mean_ms, max_ms, rows]) => ({
            query,
            calls,
            mean_ms,
            max_ms,
            total_ms: calls * mean_ms,
            rows,
        })).sort((a, b) => b.total_ms - a.total_ms),
    },
};

const REDIS: Record<View, SampleAnswer> = {
    active: {
        notice: 'Redis runs one command at a time and keeps no list of running ones. See the slow log.',
        entries: [],
    },
    top: {
        notice: 'Commands over the slowlog-log-slower-than threshold (10 ms by default). Only the command and its first key are kept.',
        entries: [
            { query: 'KEYS session:*', duration_ms: 184.2, secondsAgo: 90 },
            { query: 'SMEMBERS online:users', duration_ms: 61.7, secondsAgo: 340 },
            { query: 'HGETALL cart:8841 ?', duration_ms: 24.9, secondsAgo: 1_250 },
            { query: 'ZRANGEBYSCORE queue:delayed ?', duration_ms: 17.3, secondsAgo: 3_600 },
            { query: 'DEL cache:products ?', duration_ms: 11.8, secondsAgo: 7_400 },
        ],
    },
};

const MONGO: Record<View, SampleAnswer> = {
    active: {
        notice: '',
        entries: [
            {
                ...app,
                query: 'command app_production.orders {"aggregate":"orders","pipeline":[{"$match":{"status":"?"}},{"$group":{"_id":"?"}}]}',
                duration_ms: 12_480,
                state: 'COLLSCAN',
            },
            {
                ...app,
                query: 'update app_production.inventory {"q":{"sku":"?"},"u":{"$inc":{"reserved":"?"}}}',
                duration_ms: 3_220,
                state: 'waiting for lock',
            },
            {
                ...app,
                query: 'query app_production.customers {"find":"customers","filter":{"email":"?"}}',
                duration_ms: 42,
                state: 'IXSCAN { email: 1 }',
            },
        ],
    },
    top: {
        notice: "The slowest operations in the profiler's recent history.",
        entries: [
            {
                ...app,
                query: 'command app_production.orders {"aggregate":"orders","pipeline":[{"$match":{"status":"?"}}]}',
                duration_ms: 8_730,
                rows: 38_520,
                state: 'COLLSCAN',
                secondsAgo: 420,
            },
            {
                ...app,
                query: 'query app_production.products {"find":"products","filter":{"tags":"?"},"sort":{"price":1}}',
                duration_ms: 1_940,
                rows: 101,
                state: 'COLLSCAN',
                secondsAgo: 1_900,
            },
            {
                ...app,
                query: 'update app_production.sessions {"q":{"user_id":"?"},"u":{"$set":{"seen_at":"?"}}}',
                duration_ms: 310,
                rows: 0,
                state: 'IXSCAN { user_id: 1 }',
                secondsAgo: 5_100,
            },
        ],
    },
};

const LIBSQL: Record<View, SampleAnswer> = {
    active: { notice: 'SQLite and libSQL have no list of running queries and no query log.', entries: [] },
    top: {
        notice: 'libSQL keeps no query log. These are the few heaviest statements its statistics remember.',
        entries: [
            {
                query: 'SELECT * FROM events WHERE payload LIKE ? ORDER BY created_at DESC',
                duration_ms: 842,
                rows: 250_000,
            },
            { query: 'SELECT count(*) FROM orders WHERE status = ?', duration_ms: 118, rows: 48_213 },
            { query: 'UPDATE users SET last_seen_at = ? WHERE id = ?', duration_ms: 14, rows: 2 },
        ],
    },
};

/** Engines without query insights yet preview as PostgreSQL. */
const SAMPLES: Partial<Record<DatabaseEngine, Record<View, SampleAnswer>>> = {
    redis: REDIS,
    mongodb: MONGO,
    libsql: LIBSQL,
};

export function sampleQueries(engine: DatabaseEngine, view: View): { notice: string; entries: QueryEntry[] } {
    const { notice, entries } = (SAMPLES[engine] ?? POSTGRES)[view];
    return {
        notice,
        entries: entries.map(({ secondsAgo, ...entry }, index) => ({
            id: `sample-${index}`,
            duration_ms: null,
            calls: null,
            mean_ms: null,
            max_ms: null,
            total_ms: null,
            rows: null,
            user: '',
            database: '',
            state: '',
            ...entry,
            at: secondsAgo === undefined ? null : new Date(Date.now() - secondsAgo * 1000).toISOString(),
        })),
    };
}
