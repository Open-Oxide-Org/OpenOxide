import { closeCompletion } from '@codemirror/autocomplete';
import { EditorView } from '@codemirror/view';
import {
    Braces,
    CirclePause,
    Database,
    Download,
    FileSpreadsheet,
    Info,
    KeyRound,
    ListTree,
    Loader2,
    Lock,
    LockOpen,
    Maximize2,
    Minimize2,
    Play,
    Plus,
    RefreshCw,
    Search,
    SquareTerminal,
    Table2,
    TriangleAlert,
    X,
} from 'lucide-react';
import {
    type ComponentProps,
    createContext,
    Fragment,
    type KeyboardEvent,
    type PointerEvent,
    type ReactNode,
    type RefObject,
    useCallback,
    useContext,
    useEffect,
    useRef,
    useState,
} from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { errorMessage } from '../../lib/errorMessage';
import {
    createColumnCache,
    redisArgument,
    sqlFamily,
    type StudioCatalog,
    studioCompletionSource,
    type StudioEngine,
    type StudioItem,
} from '../../lib/studioCompletion';
import type { StudioRead } from '../../lib/studioStructure';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { SectionHeader, SlidingGroup } from '../ListKit';
import { STATE_DOT } from '../servers/ServerSections';
import { ServiceIcon } from '../shared/ServiceIcon';
import { StudioDiagramPanel } from '../lazy';
import { type CodeLanguage, YamlCodeEditor } from '../YamlCodeEditor';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../ui/dropdown';
import { SearchSelect } from '../ui/search-select';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { ChangesBar } from './studio/ChangesBar';
import { CellSheet, CellValue, type InspectedCell } from './studio/cells';
import { NO_CHANGES, stageChanges, useChanges } from './studio/changes';
import { DataGrid } from './studio/DataGrid';
import { download, toCsv, toJson } from './studio/export';
import { FilterBar } from './studio/FilterBar';
import {
    changeCount,
    changeStatements,
    type Filter,
    insertStatement,
    saveError,
    selectQuery,
    type Sort,
    type TableChanges,
    tableMeta,
    tableName,
    transaction,
} from './studio/sql';
import { StudioStructurePanel, useStructure, useStructureCache } from './StudioStructurePanel';
import { databaseEngine, type ServiceDetail, type StudioTarget } from './types';

interface StudioSchemaResponse {
    engine: StudioEngine;
    database: string | null;
    databases?: string[];
    target_kind: 'table' | 'collection' | 'key';
    items: StudioItem[];
    cursor?: string | null;
    connected_via?: 'agent' | 'direct';
}

interface StudioQueryResponse {
    engine: StudioEngine;
    columns: string[];
    rows: unknown[][];
    row_count: number;
    truncated: boolean;
    affected_rows?: number | null;
    elapsed_ms: number;
    notice?: string | null;
}

/** A result, and what it was asked for. */
interface StudioRun extends StudioQueryResponse {
    database: string | null;
    query: string;
}

interface EngineProfile {
    label: string;
    description: string;
    language: CodeLanguage;
    placeholder: string;
}

const sqlDescription = 'Browse tables, inspect schema, and run SQL queries.';
const sqlPlaceholder = 'SELECT * FROM table_name LIMIT 50;';

const PROFILES: Record<StudioEngine, EngineProfile> = {
    postgres: {
        label: 'PostgreSQL',
        description: sqlDescription,
        language: 'sql',
        placeholder: sqlPlaceholder,
    },
    mysql: {
        label: 'MySQL',
        description: sqlDescription,
        language: 'sql',
        placeholder: sqlPlaceholder,
    },
    mariadb: {
        label: 'MariaDB',
        description: sqlDescription,
        language: 'sql',
        placeholder: sqlPlaceholder,
    },
    libsql: {
        label: 'libSQL',
        description: sqlDescription,
        language: 'sql',
        placeholder: sqlPlaceholder,
    },
    mongodb: {
        label: 'MongoDB',
        description: 'Browse collections, inspect indexes, and run commands.',
        language: 'json',
        placeholder: '{"find": "collection", "filter": {}, "limit": 50}',
    },
    redis: {
        label: 'Redis',
        description: 'Browse keys, inspect values, and run Redis commands.',
        language: 'redis',
        placeholder: 'GET key',
    },
};

const formatter = new Intl.NumberFormat();
const ROW_LIMIT = 500;
/** One row past the limit, so a longer table comes back marked as truncated. */
const BROWSE_ROWS = ROW_LIMIT + 1;
const TIMEOUT_SECS = 30;
const NO_ITEMS: StudioItem[] = [];
const NO_COLUMNS: string[] = [];
const NO_DATABASES: string[] = [];
const EDITOR_HEIGHT = { inline: 160, expanded: 320 };
const EDITOR_MIN_HEIGHT = 66;
/** Toolbar, drag handle and enough of the results to stay usable. */
const RESERVED_HEIGHT = 220;
const EDITOR_HEIGHT_KEY = 'studio-editor-height';
/** Returning to the tab refreshes the explorer, but no more often than this. */
const FOCUS_REFRESH_MS = 15_000;

/** Query text that may change the tables, keys or row counts in the explorer. */
const SQL_CHANGES = /\b(create|drop|alter|truncate|rename|use|insert|update|delete|replace|grant|revoke)\b/i;
const CHANGES: Record<StudioEngine, RegExp> = {
    postgres: SQL_CHANGES,
    mysql: SQL_CHANGES,
    mariadb: SQL_CHANGES,
    libsql: SQL_CHANGES,
    redis: /^\s*(set|setex|mset|del|unlink|flushdb|flushall|hset|lpush|rpush|sadd|zadd|rename|expire|persist)\b/im,
    mongodb: /"(insert|update|delete|findAndModify|(drop|create|rename)\w*)"\s*:/i,
};

/** CodeMirror ships its own theme, so these need to outrank it. */
const editorChrome = cn(
    '[&_.cm-editor]:text-[13px]! [&_.cm-scroller]:leading-[22px]! [&_.cm-content]:py-2!',
    '[&_.cm-foldGutter]:hidden! [&_.cm-placeholder]:font-normal [&_.cm-placeholder]:text-muted-foreground/60',
    '[&_.cm-lineNumbers_.cm-gutterElement]:min-w-11! [&_.cm-lineNumbers_.cm-gutterElement]:pr-3!',
    '[&_.cm-editor:not(.cm-focused)_.cm-activeLine]:bg-transparent!',
    '[&_.cm-editor:not(.cm-focused)_.cm-activeLineGutter]:bg-transparent!',
);

function starterQuery(engine: StudioEngine, item: StudioItem, rows = 50): string {
    if (engine === 'mongodb') return JSON.stringify({ find: item.name, limit: rows });
    if (engine === 'redis') {
        const key = redisArgument(item.name);
        const reads: Record<string, string> = {
            string: `GET ${key}`,
            hash: `HGETALL ${key}`,
            list: `LRANGE ${key} 0 ${rows - 1}`,
            set: `SSCAN ${key} 0 COUNT ${rows}`,
            zset: `ZRANGE ${key} 0 ${rows - 1} WITHSCORES`,
            stream: `XRANGE ${key} - + COUNT ${rows}`,
        };
        return reads[item.type ?? ''] ?? `TYPE ${key}`;
    }
    const mark = engine === 'mysql' || engine === 'mariadb' ? '`' : '"';
    const quote = (name: string) => `${mark}${name.replaceAll(mark, mark + mark)}${mark}`;
    const table = item.schema ? `${quote(item.schema)}.${quote(item.name)}` : quote(item.name);
    return `SELECT * FROM ${table} LIMIT ${rows};`;
}

async function studioRequest<T>(url: string, signal: AbortSignal, body?: unknown): Promise<T> {
    const response = await fetch(url, {
        method: body === undefined ? 'GET' : 'POST',
        headers: {
            Accept: 'application/json',
            ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
            'X-XSRF-TOKEN': csrfToken(),
        },
        credentials: 'same-origin',
        body: body === undefined ? undefined : JSON.stringify(body),
        signal,
    });
    const data: unknown = await response.json().catch(() => null);
    if (!response.ok || data === null) {
        throw new Error(errorMessage(data) ?? `Request failed (${response.status}).`);
    }
    return data as T;
}

const failureText = (failure: unknown) =>
    failure instanceof TypeError || !(failure instanceof Error) ? 'The panel could not be reached.' : failure.message;

const itemKey = (item: StudioItem) => `${item.schema}.${item.name}`;

function appendPage(previous: StudioSchemaResponse, next: StudioSchemaResponse): StudioSchemaResponse {
    // Redis SCAN may hand out the same key twice.
    const seen = new Set(previous.items.map(itemKey));
    return { ...next, items: [...previous.items, ...next.items.filter((item) => !seen.has(itemKey(item)))] };
}

const nextCursor = (schema: StudioSchemaResponse | null) =>
    schema?.cursor && schema.cursor !== '0' ? schema.cursor : null;

/** `quiet` refreshes what is on screen in place; `busy` is a load the user is waiting on. */
type SchemaStatus = 'idle' | 'quiet' | 'busy';

function useSchema(
    serviceId: number,
    target: string | null,
    database: string | null,
    pattern: string,
    running: boolean,
    onDatabaseGone: () => void,
) {
    const [schema, setSchema] = useState<StudioSchemaResponse | null>(null);
    // Kept apart from the schema, so a database that fails to load can still be switched away from.
    const [databases, setDatabases] = useState(NO_DATABASES);
    const [status, setStatus] = useState<SchemaStatus>('busy');
    const [error, setError] = useState<string | null>(null);
    const request = useRef<AbortController | null>(null);
    const inFlight = useRef<SchemaStatus>('idle');
    const refreshQueued = useRef(false);
    const pages = useRef(1);
    const fetchedAt = useRef(0);
    const latestRefresh = useRef(() => {});

    const load = useCallback(
        async ({ cursor, quiet = false }: { cursor?: string; quiet?: boolean } = {}) => {
            // A refresh waits for a load in progress instead of cancelling it.
            if (quiet && inFlight.current === 'busy') {
                refreshQueued.current = true;
                return;
            }
            if (inFlight.current === 'quiet' && cursor) refreshQueued.current = true;
            request.current?.abort();
            const controller = new AbortController();
            request.current = controller;
            inFlight.current = quiet ? 'quiet' : 'busy';
            fetchedAt.current = Date.now();
            setStatus(inFlight.current);
            if (!quiet) setError(null);

            const fetchPage = async (from: string | null | undefined, within = database) => {
                const params = new URLSearchParams({ limit: '200' });
                if (target !== null) params.set('target', target);
                if (within !== null) params.set('database', within);
                if (pattern) params.set('pattern', pattern);
                if (from) params.set('cursor', from);
                const page = await studioRequest<StudioSchemaResponse>(
                    `/services/${serviceId}/studio/schema?${params}`,
                    controller.signal,
                );
                controller.signal.throwIfAborted();
                return page;
            };

            try {
                let next = await fetchPage(cursor);
                // Keeps the pages already loaded, so the list does not shrink under the user.
                for (let page = 1; quiet && page < pages.current && nextCursor(next); page++) {
                    next = appendPage(next, await fetchPage(next.cursor));
                }
                if (!quiet) pages.current = cursor ? pages.current + 1 : 1;
                setError(null);
                setDatabases(next.databases ?? NO_DATABASES);
                setSchema((previous) => (cursor && previous ? appendPage(previous, next) : next));
            } catch (failure) {
                if (controller.signal.aborted) return;
                if (!quiet) {
                    if (!cursor) setSchema(null);
                    setError(failureText(failure));
                } else if (database !== null) {
                    // A refresh fails quietly, unless the database being browsed has been dropped.
                    const fallback = await fetchPage(null, null).catch(() => null);
                    if (controller.signal.aborted) return;
                    if (fallback?.databases && !fallback.databases.includes(database)) onDatabaseGone();
                }
            }
            inFlight.current = 'idle';
            setStatus('idle');
            if (refreshQueued.current) {
                refreshQueued.current = false;
                latestRefresh.current();
            }
        },
        [serviceId, target, database, pattern, onDatabaseGone],
    );

    useEffect(() => {
        void load();
        return () => {
            request.current?.abort();
            inFlight.current = 'idle';
        };
    }, [load, running]);

    useEffect(() => {
        latestRefresh.current = () => void load({ quiet: true });
    }, [load]);

    /** Stable, and always reads the database and pattern on screen now. */
    const refresh = useCallback(() => latestRefresh.current(), []);

    useEffect(() => {
        if (!running) return;
        const onReturn = () => {
            if (document.visibilityState === 'visible' && Date.now() - fetchedAt.current >= FOCUS_REFRESH_MS) refresh();
        };
        document.addEventListener('visibilitychange', onReturn);
        window.addEventListener('focus', onReturn);
        return () => {
            document.removeEventListener('visibilitychange', onReturn);
            window.removeEventListener('focus', onReturn);
        };
    }, [running, refresh]);

    /** Drops the previous database's items and cursor before the next one has loaded. */
    const reset = (next: string) =>
        setSchema((previous) => previous && { ...previous, database: next, items: [], cursor: null });

    return { schema, databases, status, error, load, refresh, reset };
}

function useQueryRunner(serviceId: number, target: string | null) {
    const [result, setResult] = useState<StudioRun | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [running, setRunning] = useState(false);
    const [run, setRun] = useState(0);
    const request = useRef<AbortController | null>(null);
    useEffect(() => () => request.current?.abort(), []);

    const execute = useCallback(
        async (query: string, readOnly: boolean, database: string | null) => {
            if (!query.trim()) return;
            request.current?.abort();
            const controller = new AbortController();
            request.current = controller;
            setRunning(true);
            setError(null);
            try {
                const next = await studioRequest<StudioQueryResponse>(
                    `/services/${serviceId}/studio/query`,
                    controller.signal,
                    {
                        query,
                        target: target ?? undefined,
                        database: database ?? undefined,
                        read_only: readOnly,
                        limit: ROW_LIMIT,
                        timeout_secs: TIMEOUT_SECS,
                    },
                );
                setResult({ ...next, database, query });
                setRun((count) => count + 1);
            } catch (failure) {
                if (controller.signal.aborted) return;
                setResult(null);
                setError(failureText(failure));
            }
            if (!controller.signal.aborted) setRunning(false);
        },
        [serviceId, target],
    );

    return { result, error, running, run, execute };
}

/** One completion source for the editor's lifetime, fed with whatever is loaded now. */
function useStudioCompletions(
    serviceId: number,
    target: string | null,
    catalog: Omit<StudioCatalog, 'read'>,
    writes: number,
) {
    const latest = useRef(catalog);
    const [{ cache, source }] = useState(() => {
        const cache = createColumnCache();
        const read = async (query: string, database: string | null) => {
            const response = await studioRequest<StudioQueryResponse>(
                `/services/${serviceId}/studio/query`,
                AbortSignal.timeout(TIMEOUT_SECS * 1000),
                {
                    query,
                    target: target ?? undefined,
                    database: database ?? undefined,
                    read_only: true,
                    limit: 1000,
                    timeout_secs: 10,
                },
            );
            return response.rows;
        };
        const snapshot = (): StudioCatalog => {
            const current = latest.current;
            return { ...current, read: (query) => read(query, current.database) };
        };
        return { cache, source: studioCompletionSource(snapshot, cache) };
    });
    useEffect(() => {
        latest.current = catalog;
    });
    // A reloaded schema or a write may have changed the columns.
    useEffect(() => cache.clear(), [cache, catalog.items, writes]);
    return source;
}

function ErrorBanner({ message, className }: { message: string; className?: string }) {
    return (
        <div
            role="alert"
            className={cn(
                'flex items-start gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive',
                className,
            )}
        >
            <TriangleAlert className="mt-px size-3.5 shrink-0" />
            <span className="min-w-0 font-mono break-words whitespace-pre-wrap">{message}</span>
        </div>
    );
}

function Explorer({
    engine,
    running,
    schema,
    databases,
    database,
    onDatabase,
    status,
    error,
    search,
    onSearch,
    onRefresh,
    onMore,
    onPick,
    active,
    onInspect,
}: {
    engine: StudioEngine;
    running: boolean;
    schema: StudioSchemaResponse | null;
    databases: string[];
    database: string | null;
    onDatabase: (value: string) => void;
    status: SchemaStatus;
    error: string | null;
    search: string;
    onSearch: (value: string) => void;
    onRefresh: () => void;
    onMore: (cursor: string) => void;
    onPick: (item: StudioItem) => void;
    active: StudioItem | null;
    onInspect: (item: StudioItem) => void;
}) {
    const searchInput = useRef<HTMLInputElement>(null);
    const isRedis = engine === 'redis';
    const noun = isRedis ? 'keys' : engine === 'mongodb' ? 'collections' : 'tables';
    const needle = search.trim().toLowerCase();
    // Redis filters on the server, where the keys that are not loaded yet live.
    const items = (schema?.items ?? []).filter(
        (item) => isRedis || `${item.schema ?? ''}.${item.name}`.toLowerCase().includes(needle),
    );
    const cursor = nextCursor(schema);
    const busy = status === 'busy';
    const Icon = isRedis ? KeyRound : Table2;
    const switchable = databases.length >= 2;
    const databaseLabel = (name: string) => (isRedis ? `db${name}` : name);
    const connection = schema?.connected_via
        ? ` · Connected ${schema.connected_via === 'agent' ? 'via Agent' : 'directly'}`
        : '';

    return (
        <aside className="flex max-h-72 min-h-0 shrink-0 flex-col border-b border-border/60 bg-muted/30 lg:max-h-none lg:w-64 lg:border-r lg:border-b-0">
            <div className="flex h-9 shrink-0 items-stretch border-b border-border/60 bg-muted/30">
                {switchable ? (
                    <SearchSelect
                        variant="toolbar"
                        active
                        searchable
                        className="h-full min-w-0 flex-1 gap-2 rounded-none border-0 bg-transparent pr-2 pl-3 text-xs hover:bg-muted/60 focus-visible:-outline-offset-2 data-popup-open:bg-muted/60 [&>span:nth-child(2)]:max-w-none [&>span:nth-child(2)]:min-w-0 [&>span:nth-child(2)]:flex-1 [&>span:nth-child(2)]:text-left [&_svg]:size-3.5"
                        aria-label="Database"
                        searchPlaceholder="Search databases…"
                        emptyText="No databases match"
                        triggerIcon={<Database />}
                        options={databases.map((name) => ({ value: name, label: databaseLabel(name) }))}
                        value={database ?? ''}
                        onValueChange={onDatabase}
                    />
                ) : (
                    <div className="flex min-w-0 flex-1 items-center gap-2 pr-2 pl-3">
                        <Database className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="truncate text-xs font-medium">{database ?? PROFILES[engine].label}</span>
                        {database && (
                            <span className="shrink-0 text-[11px] text-muted-foreground">{PROFILES[engine].label}</span>
                        )}
                    </div>
                )}
                <button
                    type="button"
                    className="flex w-9 shrink-0 cursor-pointer items-center justify-center border-l border-border/60 text-muted-foreground transition-colors outline-none hover:bg-muted/60 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                    aria-label={`Refresh ${noun}`}
                    aria-busy={status !== 'idle'}
                    title={`${status === 'idle' ? `Refresh ${noun}` : 'Refreshing…'}${connection}`}
                    onClick={onRefresh}
                >
                    <RefreshCw className={cn('size-3.5', status !== 'idle' && 'animate-spin')} />
                </button>
            </div>
            <div className="relative flex h-8 shrink-0 border-b border-border/60 transition-[color,box-shadow] has-[input:focus-visible]:border-ring has-[input:focus-visible]:ring-2 has-[input:focus-visible]:ring-ring/25 has-[input:focus-visible]:ring-inset">
                <Search className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground" />
                <input
                    ref={searchInput}
                    type="search"
                    value={search}
                    onChange={(event) => onSearch(event.target.value)}
                    placeholder={isRedis ? 'Pattern, e.g. user:*' : `Search ${noun}…`}
                    aria-label={`Search ${noun}`}
                    spellCheck={false}
                    autoComplete="off"
                    className="h-full min-w-0 flex-1 bg-transparent pr-2 pl-8.5 text-xs outline-none placeholder:text-muted-foreground/80 [&::-webkit-search-cancel-button]:hidden"
                />
                {search && (
                    <button
                        type="button"
                        className="flex w-9 shrink-0 cursor-pointer items-center justify-center text-muted-foreground transition-colors outline-none hover:bg-muted/60 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                        aria-label="Clear search"
                        title="Clear search"
                        onClick={() => {
                            onSearch('');
                            searchInput.current?.focus();
                        }}
                    >
                        <X className="size-3.5" />
                    </button>
                )}
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto p-1">
                {error && (
                    <div className="space-y-2 p-2">
                        <ErrorBanner message={error} />
                        {!running && (
                            <p className="text-[11px] text-muted-foreground">
                                The database is not running. Start or deploy it, then refresh.
                            </p>
                        )}
                    </div>
                )}
                {items.map((item) => {
                    const current = active !== null && itemKey(item) === itemKey(active);
                    return (
                        <div
                            key={itemKey(item)}
                            className={cn('group relative rounded-md hover:bg-muted', current && 'bg-muted')}
                        >
                            <button
                                type="button"
                                onClick={() => onPick(item)}
                                aria-current={current || undefined}
                                title={item.schema ? `${item.schema}.${item.name}` : item.name}
                                className="flex w-full cursor-pointer items-center gap-2 rounded-md py-1.5 pr-7 pl-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                                <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                                <span className="min-w-0 flex-1 truncate font-mono text-xs">
                                    {item.schema && item.schema !== 'public' && item.schema !== database && (
                                        <span className="text-muted-foreground">{item.schema}.</span>
                                    )}
                                    {item.name}
                                </span>
                            </button>
                            <button
                                type="button"
                                onClick={() => onInspect(item)}
                                aria-label={`Structure of ${item.name}`}
                                title="Structure"
                                className={cn(
                                    'absolute inset-y-0 right-1 my-auto grid size-5 cursor-pointer place-items-center rounded text-muted-foreground opacity-0 outline-none group-hover:opacity-100 hover:bg-foreground/10 hover:text-foreground focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50',
                                    current && 'opacity-100',
                                )}
                            >
                                <ListTree className="size-3.5" />
                            </button>
                        </div>
                    );
                })}
                {!error && items.length === 0 && (
                    <p className="px-2 py-6 text-center text-xs text-muted-foreground">
                        {busy ? 'Loading…' : `No ${noun} found.`}
                    </p>
                )}
                {cursor && (
                    <Button
                        variant="ghost"
                        size="sm"
                        className="mt-1 w-full"
                        disabled={busy}
                        onClick={() => onMore(cursor)}
                    >
                        {busy && <Loader2 className="animate-spin" />}
                        Load more
                    </Button>
                )}
            </div>
        </aside>
    );
}

/** Results sit inside the workspace frame, so they drop their own card. */
const flush = 'rounded-none border-0 bg-transparent';

function ResultTable({ result, sql }: { result: StudioQueryResponse; sql: boolean }) {
    const pagination = usePagination(result.rows, 'studio-results', 50);
    const [cell, setCell] = useState<InspectedCell | null>(null);
    const offset = (pagination.page - 1) * pagination.pageSize;

    return (
        <>
            <DataTable
                className={flush}
                head={
                    <>
                        <Th first width={72} icon={<></>}>
                            <span>#</span>
                        </Th>
                        {result.columns.map((column, index) => (
                            <Th key={index} width={200} icon={<></>}>
                                <span className="font-mono">{column}</span>
                            </Th>
                        ))}
                    </>
                }
                footer={<PaginationFooter pagination={pagination} noun="row" />}
            >
                {pagination.paged.map((row, rowIndex) => (
                    <Tr key={offset + rowIndex}>
                        <Td first muted mono height={36}>
                            {offset + rowIndex + 1}
                        </Td>
                        {row.map((value, index) => (
                            <Td key={index} mono height={36}>
                                <button
                                    type="button"
                                    onClick={() =>
                                        setCell({
                                            columns: result.columns,
                                            values: row,
                                            index,
                                            row: offset + rowIndex,
                                        })
                                    }
                                    className="block w-full cursor-pointer truncate text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                                >
                                    <CellValue value={value} />
                                </button>
                            </Td>
                        ))}
                    </Tr>
                ))}
            </DataTable>
            <CellSheet cell={cell} onClose={() => setCell(null)} sql={sql} />
        </>
    );
}

export type View = 'data' | 'query' | 'structure' | 'diagram';

const VIEWS: { value: View; label: string }[] = [
    { value: 'data', label: 'Data' },
    { value: 'query', label: 'Query' },
    { value: 'structure', label: 'Structure' },
];
/** SQL engines declare their relations, so they alone have a diagram to draw. */
const SQL_VIEWS: typeof VIEWS = [...VIEWS, { value: 'diagram', label: 'Diagram' }];
const ViewList = createContext(VIEWS);

const viewTab = 'h-6 rounded px-2.5 text-xs font-medium';
const viewTabList = 'flex shrink-0 rounded-md bg-muted p-0.5';

/**
 * Every view has its own toolbar, so the tabs float above them as one element: the pill can then glide across a
 * switch, and focus stays put. Belongs in the positioned workspace pane, over a `ViewTabsSpace` in each toolbar.
 */
export function ViewTabs({ view, onView }: { view: View; onView: (view: View) => void }) {
    const views = useContext(ViewList);
    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const index = views.findIndex(({ value }) => value === view);
        const next = {
            ArrowRight: (index + 1) % views.length,
            ArrowLeft: (index + views.length - 1) % views.length,
            Home: 0,
            End: views.length - 1,
        }[event.key];
        if (next === undefined) return;
        event.preventDefault();
        onView(views[next].value);
        event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus();
    };

    return (
        <SlidingGroup
            role="tablist"
            aria-label="Workspace view"
            activeKey={view}
            pillClassName="rounded bg-card shadow-sm"
            // The first row of a 36px toolbar, centred.
            className={cn(viewTabList, 'absolute top-[3.5px] left-2 z-10')}
            onKeyDown={onKeyDown}
        >
            {views.map(({ value, label }) => (
                <button
                    key={value}
                    type="button"
                    role="tab"
                    aria-selected={view === value}
                    data-active={view === value}
                    tabIndex={view === value ? 0 : -1}
                    onClick={() => onView(value)}
                    className={cn(
                        viewTab,
                        'relative z-10 cursor-pointer transition-colors duration-150 outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                        view === value ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    {label}
                </button>
            ))}
        </SlidingGroup>
    );
}

/** Holds the floating tabs' place in a toolbar. */
export function ViewTabsSpace() {
    const views = useContext(ViewList);
    return (
        <div aria-hidden="true" className={cn(viewTabList, 'invisible')}>
            {views.map(({ value, label }) => (
                <span key={value} className={viewTab}>
                    {label}
                </span>
            ))}
        </div>
    );
}

/** Fades a view in as it is shown. Opacity alone, so nothing the editor or tables measure ever moves. */
const reveal = 'transition-opacity duration-150 motion-reduce:transition-none starting:opacity-0';

function ToolButton({ label, className, ...props }: ComponentProps<typeof Button> & { label: string }) {
    return (
        <Button
            variant="ghost"
            size="icon-sm"
            className={cn('text-muted-foreground [&_svg]:size-3.5', className)}
            aria-label={label}
            title={label}
            {...props}
        />
    );
}

const toolbarActions = 'ml-auto flex shrink-0 items-center gap-0.5 sm:gap-1.5';

function Toolbar({ children, actions }: { children?: ReactNode; actions: ReactNode }) {
    return (
        <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-1.5 gap-y-1 border-b border-border/60 bg-muted/30 px-2 py-0.5 text-xs text-muted-foreground tabular-nums sm:gap-x-3">
            <ViewTabsSpace />
            {children}
            <div className={toolbarActions}>{actions}</div>
        </div>
    );
}

function ResultSummary({ result }: { result: StudioQueryResponse }) {
    return (
        <>
            <span>
                {formatter.format(result.row_count)} {result.row_count === 1 ? 'row' : 'rows'}
            </span>
            {result.affected_rows != null && <span>{formatter.format(result.affected_rows)} affected</span>}
            <span>{formatter.format(result.elapsed_ms)} ms</span>
            {result.truncated && (
                <span className="rounded bg-amber-500/15 px-1.5 py-px font-medium text-amber-700 dark:text-amber-300">
                    Truncated
                </span>
            )}
            {result.notice && <span className="min-w-0 break-words">{result.notice}</span>}
        </>
    );
}

function Results({
    result,
    error,
    running,
    run,
    empty,
    grid,
}: {
    result: StudioQueryResponse | null;
    error: string | null;
    running: boolean;
    run: number;
    empty: ReactNode;
    grid: (result: StudioQueryResponse) => ReactNode;
}) {
    if (error) return <ErrorBanner message={error} className="m-3 overflow-y-auto" />;
    if (!result) {
        return running ? (
            <div role="status" className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
                <Loader2 className="size-4 animate-spin" />
                Loading…
            </div>
        ) : (
            empty
        );
    }
    return (
        <div className={cn('flex min-h-0 flex-1 flex-col', running && 'opacity-60')}>
            {result.columns.length > 0 ? (
                <Fragment key={run}>{grid(result)}</Fragment>
            ) : (
                <TableEmpty
                    className={cn('min-h-0 flex-1 py-8', flush)}
                    title="Statement completed"
                    hint="It returned no columns."
                />
            )}
        </div>
    );
}

function storedHeights(): typeof EDITOR_HEIGHT {
    try {
        const saved: Partial<typeof EDITOR_HEIGHT> = JSON.parse(window.localStorage.getItem(EDITOR_HEIGHT_KEY) ?? '{}');
        return {
            inline: Number(saved.inline) || EDITOR_HEIGHT.inline,
            expanded: Number(saved.expanded) || EDITOR_HEIGHT.expanded,
        };
    } catch {
        return EDITOR_HEIGHT;
    }
}

function useEditorHeight(mode: keyof typeof EDITOR_HEIGHT) {
    const [heights, setHeights] = useState(storedHeights);
    useEffect(() => {
        try {
            window.localStorage.setItem(EDITOR_HEIGHT_KEY, JSON.stringify(heights));
        } catch {
            // Storage can be unavailable; the height still holds for this visit.
        }
    }, [heights]);
    const resize = (height: number) => setHeights((previous) => ({ ...previous, [mode]: Math.round(height) }));
    return { height: heights[mode], resize, reset: () => resize(EDITOR_HEIGHT[mode]) };
}

function ResizeHandle({
    pane,
    editor,
    onResize,
    onReset,
}: {
    pane: RefObject<HTMLDivElement | null>;
    editor: RefObject<HTMLDivElement | null>;
    onResize: (height: number) => void;
    onReset: () => void;
}) {
    const origin = useRef({ y: 0, height: 0 });
    // The rendered height, which the stylesheet may hold below the chosen one.
    const rendered = () => editor.current?.offsetHeight ?? EDITOR_MIN_HEIGHT;
    const resize = (height: number) => {
        const max = (pane.current?.clientHeight ?? Infinity) - RESERVED_HEIGHT;
        onResize(Math.max(EDITOR_MIN_HEIGHT, Math.min(height, max)));
    };
    const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        origin.current = { y: event.clientY, height: rendered() };
    };
    const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        resize(origin.current.height + event.clientY - origin.current.y);
    };
    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
        event.preventDefault();
        resize(rendered() + (event.key === 'ArrowUp' ? -22 : 22));
    };

    return (
        <div
            role="separator"
            aria-orientation="horizontal"
            aria-label="Resize editor"
            tabIndex={0}
            title="Drag to resize, double-click to reset"
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onDoubleClick={onReset}
            onKeyDown={onKeyDown}
            className="group flex h-2 shrink-0 cursor-row-resize touch-none items-center justify-center border-y border-border/60 bg-muted/30 outline-none select-none hover:bg-muted focus-visible:bg-muted"
        >
            <span className="h-0.5 w-8 rounded-full bg-foreground/15 transition-colors group-hover:bg-foreground/40 group-focus-visible:bg-ring" />
        </div>
    );
}

/** A compose or linked database, with what is known of its container; `null` while nothing is. */
export type StudioTargetState = StudioTarget & { state: string | null };

const capitalize = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

export function TargetIcon({ target }: { target: StudioTarget }) {
    return (
        <ServiceIcon
            service={{
                kind: target.database_service_id === null ? 'compose' : 'database',
                // A compose service's name (`cache`, `store`) is not a product to look an icon up by.
                name: target.database_service_id === null ? null : target.name,
                db_kind: target.engine,
                image: target.image,
            }}
            className="size-4"
        />
    );
}

/** The engine's icon with the container's state on its corner. */
function TargetStateIcon({ target }: { target: StudioTargetState }) {
    return (
        <span className="relative flex shrink-0" title={target.state ? capitalize(target.state) : undefined}>
            <TargetIcon target={target} />
            {target.state && (
                <>
                    <span
                        aria-hidden
                        className={cn(
                            'absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full ring-2 ring-popover',
                            STATE_DOT[target.state] ?? 'bg-muted-foreground/40',
                        )}
                    />
                    <span className="sr-only">{capitalize(target.state)}</span>
                </>
            )}
        </span>
    );
}

function TargetPicker({
    targets,
    value,
    onChange,
    className,
}: {
    targets: StudioTargetState[];
    value: string;
    onChange: (key: string) => void;
    className: string;
}) {
    return (
        <SearchSelect
            aria-label="Container"
            className={cn('rounded-md bg-card font-mono text-xs shadow-none', className)}
            searchPlaceholder="Search containers…"
            searchable
            value={value}
            onValueChange={onChange}
            options={targets.map((target) => ({
                value: target.key,
                label: target.name,
                icon: <TargetStateIcon target={target} />,
                inlineDetail: true,
                // The dot on the icon says it is running; any other state is worth spelling out.
                detail: target.state && target.state !== 'running' ? capitalize(target.state) : undefined,
            }))}
        />
    );
}

function StudioHeader({ engine, picker }: { engine: StudioEngine; picker: ReactNode }) {
    const profile = PROFILES[engine];
    return (
        <div className="flex shrink-0 flex-wrap items-end justify-between gap-x-4 gap-y-2">
            <SectionHeader title={`${profile.label} Studio`} description={profile.description} />
            {picker && <div className="pb-1 max-sm:w-full sm:ml-auto">{picker}</div>}
        </div>
    );
}

export function DatabaseStudioTab({ service, targets }: { service: ServiceDetail; targets: StudioTargetState[] }) {
    const [picked, setPicked] = useState<string | null>(null);
    if (service.kind === 'database') {
        return <Studio service={service} target={null} running={service.status === 'running'} picker={false} />;
    }
    // Settled on the first one, so a container changing state never swaps the studio from under the user.
    const target = targets.find((item) => item.key === picked) ?? targets[0];
    if (!target) return null;

    const picker = (className: string) =>
        targets.length > 1 && (
            <TargetPicker targets={targets} value={target.key} onChange={setPicked} className={className} />
        );
    if (target.state !== null && target.state !== 'running') {
        return (
            <div className="flex w-full flex-1 flex-col gap-5">
                <StudioHeader engine={target.engine} picker={picker('h-8 w-full px-2.5 sm:w-44')} />
                <div
                    role="status"
                    className="flex flex-col items-center gap-3 rounded-xl border border-dashed border-border px-4 py-16 text-center"
                >
                    <CirclePause className="size-6 text-muted-foreground" />
                    <p className="text-sm font-medium break-all text-foreground">
                        {target.name} is {target.state === 'removed' ? 'not running' : target.state}
                    </p>
                    <p className="max-w-md text-xs text-muted-foreground">Start it to browse its data.</p>
                </div>
            </div>
        );
    }
    return (
        <Studio
            key={target.key}
            service={service}
            target={target.key}
            engineHint={target.engine}
            running
            // Flush in the studio's 36px toolbars, like the explorer's database switcher. The negative margin
            // lets it fill the bar without making the row any taller.
            picker={picker(
                '-my-[3.5px] h-[35px] w-32 shrink-0 gap-2 rounded-none border-0 border-x border-border/60 bg-transparent px-2.5 hover:bg-muted/60 focus-visible:ring-inset data-popup-open:bg-muted/60 sm:w-44 sm:px-3',
            )}
        />
    );
}

function Studio({
    service,
    target: targetKey,
    engineHint,
    running,
    picker,
}: {
    service: ServiceDetail;
    target: string | null;
    engineHint?: StudioEngine;
    running: boolean;
    picker: ReactNode;
}) {
    const [selected, setSelected] = useState<string | null>(null);
    const [search, setSearch] = useState('');
    const [pattern, setPattern] = useState('');
    const [query, setQuery] = useState('');
    /** The last starter put in the editor, which may be replaced as long as it is unedited. */
    const [starter, setStarter] = useState('');
    const [readOnly, setReadOnly] = useState(true);
    const [expanded, setExpanded] = useState(false);
    const editorHeight = useEditorHeight(expanded ? 'expanded' : 'inline');
    const pane = useRef<HTMLDivElement>(null);
    const editor = useRef<HTMLDivElement>(null);
    const guessed = engineHint ?? databaseEngine(service);
    const [active, setActive] = useState<StudioItem | null>(null);
    const [view, setView] = useState<View>('data');
    const [diagramOpened, setDiagramOpened] = useState(false);
    const [diagramFocus, setDiagramFocus] = useState<{ item: StudioItem; at: number } | null>(null);
    const [reloads, setReloads] = useState(0);
    if (view === 'diagram' && !diagramOpened) setDiagramOpened(true);
    const databaseGone = useCallback(() => {
        setActive(null);
        setSelected(null);
        setSearch('');
        setPattern('');
    }, []);
    const {
        schema,
        databases,
        status,
        error: schemaError,
        load,
        refresh,
        reset,
    } = useSchema(service.id, targetKey, selected, pattern, running, databaseGone);
    const database = selected ?? schema?.database ?? null;
    const engine = schema?.engine ?? guessed;
    const profile = PROFILES[engine];
    const noun = engine === 'redis' ? 'key' : engine === 'mongodb' ? 'collection' : 'table';
    const browser = useQueryRunner(service.id, targetKey);
    const runner = useQueryRunner(service.id, targetKey);
    const sql = engine !== 'mongodb' && engine !== 'redis';
    const family = sqlFamily(engine);
    const [filter, setFilter] = useState<Filter | null>(null);
    const [sort, setSort] = useState<Sort | null>(null);
    const [writes, setWrites] = useState(0);
    const structures = useStructureCache(schema?.items ?? NO_ITEMS, writes);
    // libSQL has a single database and refuses to be told its name.
    const target = engine === 'libsql' ? null : database;
    const read = useCallback<StudioRead>(
        (statement, timeoutSecs = 10) =>
            studioRequest<StudioQueryResponse>(
                `/services/${service.id}/studio/query`,
                AbortSignal.timeout(TIMEOUT_SECS * 1000),
                {
                    query: statement,
                    target: targetKey ?? undefined,
                    database: target ?? undefined,
                    read_only: true,
                    limit: 1000,
                    timeout_secs: timeoutSecs,
                },
            ),
        [service.id, targetKey, target],
    );
    const structure = useStructure(structures, engine, database, sql ? active : null, read);
    const meta = structure?.structure?.kind === 'sql' ? tableMeta(structure.structure) : null;
    /** The rows of an item, narrowed and ordered as asked. */
    const rowsQuery = (item: StudioItem, where: Filter | null, order: Sort | null) =>
        sql
            ? selectQuery(item, family, { filter: where, sort: order, meta, limit: BROWSE_ROWS })
            : starterQuery(engine, item, BROWSE_ROWS);
    /** The query behind the rows on screen, kept as sent so a late structure lookup cannot disown them. */
    const [browseQuery, setBrowseQuery] = useState<string | null>(null);
    const fetchRows = (item: StudioItem, where: Filter | null, order: Sort | null) => {
        const next = rowsQuery(item, where, order);
        setBrowseQuery(next);
        void browser.execute(next, true, selected);
    };
    // Rows of the item picked before this one are not shown under its name.
    const data = browser.result?.query === browseQuery && browser.result?.database === selected ? browser.result : null;
    const ran = runner.result?.database === selected ? runner.result : null;
    const completions = useStudioCompletions(
        service.id,
        targetKey,
        {
            engine,
            database,
            items: schema?.items ?? NO_ITEMS,
            resultColumns: (ran ?? data)?.columns ?? NO_COLUMNS,
        },
        writes,
    );
    const table = JSON.stringify([service.id, targetKey, database, active?.schema, active?.name]);
    const changes = useChanges(table);
    const pending = changeCount(changes);
    const [saving, setSaving] = useState(false);
    const [failed, setFailed] = useState<{ table: string; message: string } | null>(null);
    const nextInsert = useRef(Date.now());
    /** What is on screen now, for a save that finishes after the user has moved on. */
    const onScreen = useRef({ table, browseQuery, selected });
    useEffect(() => {
        onScreen.current = { table, browseQuery, selected };
    });
    const stage = (update: (current: TableChanges) => TableChanges) => {
        setFailed(null);
        stageChanges(table, update);
    };
    const uneditable = !meta
        ? (structure?.error ?? structure?.structure?.kind === 'sql')
            ? 'The table’s structure could not be read, so rows cannot be edited.'
            : null
        : meta.view
          ? 'Views cannot be edited.'
          : !meta.identity.length
            ? 'This table has no primary key or unique column, so its rows cannot be edited.'
            : null;
    const editable = sql && !readOnly && meta !== null && uneditable === null;
    const statements = pending && meta && active ? changeStatements(changes, active, family, meta) : null;
    const script =
        statements &&
        transaction(
            statements.map((statement) => statement.sql),
            family,
        );

    const save = async () => {
        if (!statements || !script || saving || readOnly) return;
        // The server takes at most 100 statements and 100,000 characters at once.
        if (statements.length > 98 || script.length > 100_000) {
            setFailed({ table, message: 'Too much to save at once. Discard some changes and save in batches.' });
            return;
        }
        const saved = changes;
        setSaving(true);
        setFailed(null);
        try {
            await studioRequest<StudioQueryResponse>(
                `/services/${service.id}/studio/query`,
                AbortSignal.timeout((TIMEOUT_SECS + 10) * 1000),
                {
                    query: script,
                    target: targetKey ?? undefined,
                    database: selected ?? undefined,
                    read_only: false,
                    limit: ROW_LIMIT,
                    timeout_secs: TIMEOUT_SECS,
                },
            );
            stageChanges(table, (current) => (current === saved ? NO_CHANGES : current));
            toast.success('Changes saved');
            setWrites((count) => count + 1);
            refresh();
            const now = onScreen.current;
            if (now.table === table && now.browseQuery) void browser.execute(now.browseQuery, true, now.selected);
        } catch (failure) {
            setFailed({ table, message: saveError(failureText(failure), statements) });
        }
        setSaving(false);
    };

    const browse = (where: Filter | null, order: Sort | null) => {
        if (!active) return;
        setFilter(where);
        setSort(order);
        fetchRows(active, where, order);
    };

    const sortBy = (column: string) =>
        browse(
            filter,
            sort?.column !== column
                ? { column, direction: 'asc' }
                : sort.direction === 'asc'
                  ? { column, direction: 'desc' }
                  : null,
        );

    const exportRows = (format: 'csv' | 'json') => {
        if (!data || !active) return;
        const rows = data.rows.slice(0, ROW_LIMIT);
        if (format === 'csv') download(`${active.name}.csv`, 'text/csv', toCsv(data.columns, rows));
        else download(`${active.name}.json`, 'application/json', toJson(data.columns, rows));
        if (data.truncated)
            toast.info(`Exported the ${formatter.format(rows.length)} rows loaded, not the whole table.`);
    };

    useEffect(() => {
        if (engine !== 'redis') return;
        const timer = window.setTimeout(() => {
            const term = search.trim();
            setPattern(term && !/[*?[]/.test(term) ? `*${term}*` : term);
        }, 300);
        return () => window.clearTimeout(timer);
    }, [engine, search]);

    useEffect(() => {
        if (!expanded) return;
        const onKey = (event: globalThis.KeyboardEvent) => {
            // An open cell inspector or editor takes Escape first.
            const busy =
                '[data-slot="sheet-content"], [data-studio-editor], [role="listbox"], [role="menu"], [role="dialog"], [role="alertdialog"], [data-diagram-search]:focus:not(:placeholder-shown)';
            if (event.key !== 'Escape' || document.querySelector(busy)) {
                return;
            }
            setExpanded(false);
        };
        window.addEventListener('keydown', onKey, true);
        return () => window.removeEventListener('keydown', onKey, true);
    }, [expanded]);

    const execute = () => {
        if (runner.running) return;
        const changes = !readOnly || CHANGES[engine].test(query);
        void runner.execute(query, readOnly, selected).then(() => {
            if (!changes) return;
            // Even a failed script may have applied some of its statements.
            setWrites((count) => count + 1);
            refresh();
            if (browseQuery) void browser.execute(browseQuery, true, selected);
        });
    };

    // Captured before CodeMirror, which would otherwise insert a blank line.
    const runShortcut = (event: KeyboardEvent) => {
        if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey)) return;
        event.preventDefault();
        event.stopPropagation();
        const view = event.target instanceof HTMLElement ? EditorView.findFromDOM(event.target) : null;
        if (view) closeCompletion(view);
        execute();
    };

    const seed = (item: StudioItem) => {
        const next = starterQuery(engine, item);
        setQuery(next);
        setStarter(next);
    };

    const open = (item: StudioItem, next: View) => {
        // Reopening the table on screen keeps its filter and order.
        const same = active !== null && itemKey(item) === itemKey(active);
        if (!same) {
            setFilter(null);
            setSort(null);
        }
        setActive(item);
        setView(next);
        // A query the user has written stays in the editor.
        if (!query.trim() || query === starter) seed(item);
        fetchRows(item, same ? filter : null, same ? sort : null);
    };

    const openFromDiagram = (item: StudioItem, next: View) => {
        // The explorer's own entry carries the row estimate and type that the diagram does not.
        const listed = schema?.items.find(
            (entry) => entry.name === item.name && (!entry.schema || !item.schema || entry.schema === item.schema),
        );
        open(listed ?? item, next);
    };

    const switchDatabase = (next: string) => {
        if (next === database) return;
        setActive(null);
        setFilter(null);
        setSort(null);
        setSelected(next);
        setSearch('');
        setPattern('');
        reset(next);
    };

    const expand = (
        <ToolButton label={expanded ? 'Restore (Esc)' : 'Expand'} onClick={() => setExpanded(!expanded)}>
            {expanded ? <Minimize2 /> : <Maximize2 />}
        </ToolButton>
    );
    const lock = (
        <ToolButton
            role="switch"
            aria-checked={readOnly}
            aria-label="Read-only"
            label={readOnly ? 'Read-only: click to allow writes' : 'Writes enabled: click for read-only'}
            className={cn(
                !readOnly &&
                    'bg-amber-500/15 text-amber-700 hover:bg-amber-500/25 hover:text-amber-700 dark:text-amber-300 dark:hover:bg-amber-500/25 dark:hover:text-amber-300',
            )}
            onClick={() => setReadOnly(!readOnly)}
        >
            {readOnly ? <Lock /> : <LockOpen />}
        </ToolButton>
    );
    const actions = (
        <>
            {active && (
                <ToolButton
                    label={`Query this ${noun}`}
                    onClick={() => {
                        seed(active);
                        setView('query');
                    }}
                >
                    <SquareTerminal />
                </ToolButton>
            )}
            {expand}
        </>
    );
    const nothingPicked = (title: string) => (
        <TableEmpty
            className={cn('min-h-0 flex-1 py-8', flush)}
            icon={<Table2 className="size-6" />}
            title={title}
            hint={`Pick a ${noun} from the explorer.`}
        />
    );

    return (
        <div className="flex min-h-fit w-full flex-1 flex-col gap-5 lg:min-h-0">
            <StudioHeader engine={engine} picker={false} />
            <div
                data-studio-frame
                className={cn(
                    'flex flex-col rounded-xl border bg-card lg:flex-row lg:overflow-hidden',
                    expanded
                        ? 'fixed inset-2 z-40 overflow-hidden border-border shadow-2xl sm:inset-6 [&>aside]:max-lg:max-h-48'
                        : 'min-h-fit flex-1 border-border/60 lg:min-h-0',
                )}
            >
                <Explorer
                    engine={engine}
                    running={running}
                    schema={schema}
                    databases={databases}
                    database={database}
                    onDatabase={switchDatabase}
                    status={status}
                    error={schemaError}
                    search={search}
                    onSearch={setSearch}
                    onRefresh={() => {
                        setReloads((count) => count + 1);
                        void load();
                    }}
                    onMore={(cursor) => void load({ cursor })}
                    onPick={(item) =>
                        view === 'diagram'
                            ? setDiagramFocus({ item, at: Date.now() })
                            : open(item, view === 'query' ? 'data' : view)
                    }
                    active={active}
                    onInspect={(item) => open(item, 'structure')}
                />
                <div
                    ref={pane}
                    className={cn(
                        'relative flex min-w-0 flex-col',
                        expanded ? 'min-h-0 flex-1' : 'h-[36rem] shrink-0 lg:h-auto lg:min-h-0 lg:flex-1 lg:shrink',
                    )}
                >
                    <ViewList.Provider value={sql ? SQL_VIEWS : VIEWS}>
                        <ViewTabs view={view} onView={setView} />
                        {/* Views are hidden rather than unmounted, so pages, open cells and the editor survive a switch. */}
                        <div className={view === 'data' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
                            <Toolbar
                                actions={
                                    <>
                                        {picker}
                                        {sql && active && (
                                            <>
                                                {(uneditable ?? (readOnly ? 'Unlock writes to edit rows.' : null)) && (
                                                    <span
                                                        role="img"
                                                        tabIndex={0}
                                                        aria-label={uneditable ?? 'Unlock writes to edit rows.'}
                                                        title={uneditable ?? 'Unlock writes to edit rows.'}
                                                        className="grid size-7 place-items-center rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                                                    >
                                                        <Info className="size-3.5" />
                                                    </span>
                                                )}
                                                {lock}
                                                <ToolButton
                                                    label="Add row"
                                                    disabled={!editable || !data || saving}
                                                    onClick={() => {
                                                        const id = nextInsert.current++;
                                                        stage((current) => ({
                                                            ...current,
                                                            inserts: [...current.inserts, { id, values: {} }],
                                                        }));
                                                    }}
                                                >
                                                    <Plus />
                                                </ToolButton>
                                            </>
                                        )}
                                        {active && (
                                            <DropdownMenu>
                                                <DropdownMenuTrigger
                                                    disabled={!data?.columns.length}
                                                    render={
                                                        <ToolButton label="Export rows">
                                                            <Download />
                                                        </ToolButton>
                                                    }
                                                />
                                                <DropdownMenuContent align="end" className="min-w-40">
                                                    <DropdownMenuItem onClick={() => exportRows('csv')}>
                                                        <FileSpreadsheet />
                                                        Export as CSV
                                                    </DropdownMenuItem>
                                                    <DropdownMenuItem onClick={() => exportRows('json')}>
                                                        <Braces />
                                                        Export as JSON
                                                    </DropdownMenuItem>
                                                </DropdownMenuContent>
                                            </DropdownMenu>
                                        )}
                                        {actions}
                                    </>
                                }
                            >
                                {active && (
                                    <span
                                        title={active.name}
                                        className="min-w-0 flex-1 truncate font-mono font-medium text-foreground sm:flex-none"
                                    >
                                        {active.name}
                                    </span>
                                )}
                                {active && data && <ResultSummary result={data} />}
                            </Toolbar>
                            {sql && active && (
                                <FilterBar
                                    key={table}
                                    columns={meta?.columns.map((column) => column.name) ?? data?.columns ?? NO_COLUMNS}
                                    applied={filter}
                                    onApply={(next) => browse(next, sort)}
                                />
                            )}
                            <div className={cn('flex min-h-0 flex-1 flex-col', reveal)}>
                                {active ? (
                                    <Results
                                        result={data}
                                        error={browser.error}
                                        running={browser.running}
                                        run={browser.run}
                                        empty={null}
                                        grid={(result) => (
                                            <DataGrid
                                                name={active.name}
                                                columns={result.columns}
                                                rows={result.rows.slice(0, ROW_LIMIT)}
                                                sql={sql}
                                                sort={sort}
                                                onSort={sql ? sortBy : undefined}
                                                editing={
                                                    meta && uneditable === null && (editable || pending > 0)
                                                        ? {
                                                              meta,
                                                              changes,
                                                              stage,
                                                              frozen: !editable || saving,
                                                              numericBooleans: family !== 'postgres',
                                                          }
                                                        : null
                                                }
                                                insert={
                                                    sql
                                                        ? (columns, values) =>
                                                              insertStatement(
                                                                  tableName(active, family),
                                                                  family,
                                                                  columns.map((column, index) => [
                                                                      column,
                                                                      values[index],
                                                                  ]),
                                                                  new Map(meta?.columns.map((c) => [c.name, c.type])),
                                                              )
                                                        : undefined
                                                }
                                            />
                                        )}
                                    />
                                ) : (
                                    nothingPicked(`No ${noun} selected`)
                                )}
                            </div>
                            {script && (
                                <ChangesBar
                                    count={pending}
                                    sql={script}
                                    saving={saving}
                                    blocked={readOnly ? 'Unlock writes to save' : null}
                                    error={failed?.table === table ? failed.message : null}
                                    onDiscard={() => stage(() => NO_CHANGES)}
                                    onSave={() => void save()}
                                />
                            )}
                        </div>
                        <div className={view === 'query' ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
                            <div onKeyDownCapture={runShortcut} className="contents">
                                <Toolbar
                                    actions={
                                        <>
                                            {picker}
                                            {lock}
                                            {expand}
                                            <Button
                                                size="sm"
                                                className="h-7"
                                                title="Run (Ctrl/⌘ + Enter)"
                                                disabled={runner.running || !query.trim()}
                                                onClick={execute}
                                            >
                                                {runner.running ? <Loader2 className="animate-spin" /> : <Play />}
                                                Run
                                                <kbd className="font-sans text-[10px] font-normal opacity-60 max-sm:hidden">
                                                    Ctrl/⌘ ↵
                                                </kbd>
                                            </Button>
                                        </>
                                    }
                                />
                                <div
                                    ref={editor}
                                    style={{ height: editorHeight.height }}
                                    className={cn(
                                        'relative max-h-[calc(100%-13rem)] shrink-0',
                                        'after:pointer-events-none after:absolute after:inset-y-0 after:left-0 after:w-0.5 focus-within:after:bg-ring/60',
                                        editorChrome,
                                        reveal,
                                    )}
                                >
                                    <YamlCodeEditor
                                        value={query}
                                        onChange={setQuery}
                                        language={profile.language}
                                        placeholder={profile.placeholder}
                                        wrap
                                        completions={completions}
                                        className="min-h-0"
                                    />
                                </div>
                            </div>
                            <ResizeHandle
                                pane={pane}
                                editor={editor}
                                onResize={editorHeight.resize}
                                onReset={editorHeight.reset}
                            />
                            <div className={cn('flex min-h-0 flex-1 flex-col', reveal)}>
                                {runner.result && (
                                    <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-border/60 px-3 py-1 text-xs text-muted-foreground tabular-nums">
                                        <ResultSummary result={runner.result} />
                                    </div>
                                )}
                                <Results
                                    result={runner.result}
                                    error={runner.error}
                                    running={runner.running}
                                    run={runner.run}
                                    grid={(result) => <ResultTable result={result} sql={sql} />}
                                    empty={
                                        <TableEmpty
                                            className={cn('min-h-0 flex-1 py-8', flush)}
                                            icon={<Table2 className="size-6" />}
                                            title="No results yet"
                                            hint="Write a query and run it."
                                        />
                                    }
                                />
                            </div>
                        </div>
                        {view === 'structure' &&
                            (active ? (
                                // The panel brings its own header, dressed here as the toolbar of the other views.
                                <div className="contents [&>div>div:first-child]:bg-muted/30 [&>div>div:first-child]:py-0.5 [&>div>:last-child]:transition-opacity [&>div>:last-child]:duration-150 motion-reduce:[&>div>:last-child]:transition-none starting:[&>div>:last-child]:opacity-0">
                                    <StudioStructurePanel
                                        cache={structures}
                                        engine={engine}
                                        database={database}
                                        item={active}
                                        read={read}
                                        tabs={
                                            <>
                                                <ViewTabsSpace />
                                                <div className={cn(toolbarActions, 'order-last')}>
                                                    {picker}
                                                    {actions}
                                                </div>
                                            </>
                                        }
                                        onJump={(item) => open(item, 'structure')}
                                        onLoad={(ddl) => {
                                            setQuery(ddl);
                                            setView('query');
                                        }}
                                    />
                                </div>
                            ) : (
                                <>
                                    <Toolbar
                                        actions={
                                            <>
                                                {picker}
                                                {actions}
                                            </>
                                        }
                                    />
                                    <div className={cn('flex min-h-0 flex-1 flex-col', reveal)}>
                                        {nothingPicked('No structure to show')}
                                    </div>
                                </>
                            ))}
                        {sql && diagramOpened && (
                            <div className={view === 'diagram' ? cn('flex min-h-0 flex-1 flex-col', reveal) : 'hidden'}>
                                <StudioDiagramPanel
                                    key={database}
                                    engine={engine}
                                    scope={`${service.id}:${targetKey ?? ''}:${database ?? ''}`}
                                    name={database ?? service.name}
                                    read={read}
                                    visible={view === 'diagram' && schema !== null}
                                    version={writes + reloads}
                                    focus={diagramFocus}
                                    onOpen={openFromDiagram}
                                    expanded={expanded}
                                    tabs={<ViewTabsSpace />}
                                    actions={
                                        <>
                                            {picker}
                                            {expand}
                                        </>
                                    }
                                />
                            </div>
                        )}
                    </ViewList.Provider>
                </div>
            </div>
        </div>
    );
}
