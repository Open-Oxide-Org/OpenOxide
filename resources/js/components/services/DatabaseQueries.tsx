import { ArrowDownWideNarrow, Copy, Database, Search, ShieldAlert } from 'lucide-react';
import { type ReactNode, useCallback, useEffect, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { ClearFilters, FilterMenu, SlidingGroup, Toolbar, ToolbarMenu, ToolbarSearch } from '../ListKit';
import { DataTable, TableEmpty, Td, Th, Tr } from '../ui/table';
import { DatabaseTabLayout, useDatabaseSource } from './databaseSource';
import type { StudioTargetState } from './studio/target';
import { type Choices, facetMark, filterQueries, NO_CHOICES } from './queryFilters';
import { HighlightedQuery } from './queryHighlight';
import { EmptyState } from './ServiceMonitoringTab';
import type { DatabaseEngine, ServiceDetail } from './types';

export type View = 'active' | 'top';

export interface QueryEntry {
    id: string;
    query: string;
    duration_ms: number | null;
    calls: number | null;
    mean_ms: number | null;
    max_ms: number | null;
    total_ms: number | null;
    rows: number | null;
    user: string;
    database: string;
    state: string;
    at: string | null;
}

interface Answer {
    view: View;
    available: boolean;
    supported: boolean;
    status: string;
    notice: string;
    entries: QueryEntry[];
}

/** Running queries are watched; the slowest ones change too slowly to be worth polling. */
const ACTIVE_POLL_MS = 5_000;

const VIEWS: { id: View; label: string }[] = [
    { id: 'active', label: 'Active' },
    { id: 'top', label: 'Slow / Top' },
];

const millis = (value: number) =>
    value >= 60_000
        ? `${(value / 60_000).toFixed(1)} min`
        : value >= 1000
          ? `${(value / 1000).toFixed(2)} s`
          : `${value.toFixed(value < 10 ? 2 : 0)} ms`;

const time = (at: string) => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

type SortKey = 'duration_ms' | 'calls' | 'mean_ms' | 'max_ms' | 'total_ms' | 'rows';
type Sort = { by: SortKey; direction: 'asc' | 'desc' } | null;

const SORTS: { id: SortKey; label: string }[] = [
    { id: 'duration_ms', label: 'Duration' },
    { id: 'total_ms', label: 'Total time' },
    { id: 'mean_ms', label: 'Avg time' },
    { id: 'max_ms', label: 'Max time' },
    { id: 'calls', label: 'Calls' },
    { id: 'rows', label: 'Rows' },
];

const isSortKey = (key: keyof QueryEntry): key is SortKey => SORTS.some((sort) => sort.id === key);

/** A column is shown only when the engine reported it for some entry. */
const COLUMNS: {
    key: keyof QueryEntry;
    title: string;
    width: number;
    show: (entry: QueryEntry) => ReactNode;
    right?: boolean;
}[] = [
    { key: 'at', title: 'Time', width: 100, show: (e) => (e.at ? time(e.at) : '—') },
    {
        key: 'duration_ms',
        title: 'Duration',
        width: 130,
        right: true,
        show: (e) => (e.duration_ms === null ? '—' : millis(e.duration_ms)),
    },
    { key: 'state', title: 'State', width: 260, show: (e) => e.state || '—' },
    { key: 'user', title: 'User', width: 120, show: (e) => e.user || '—' },
    { key: 'database', title: 'Database', width: 150, show: (e) => e.database || '—' },
    { key: 'calls', title: 'Calls', width: 90, right: true, show: (e) => e.calls?.toLocaleString() ?? '—' },
    {
        key: 'mean_ms',
        title: 'Mean',
        width: 100,
        right: true,
        show: (e) => (e.mean_ms === null ? '—' : millis(e.mean_ms)),
    },
    { key: 'max_ms', title: 'Max', width: 100, right: true, show: (e) => (e.max_ms === null ? '—' : millis(e.max_ms)) },
    {
        key: 'total_ms',
        title: 'Total',
        width: 100,
        right: true,
        show: (e) => (e.total_ms === null ? '—' : millis(e.total_ms)),
    },
    { key: 'rows', title: 'Rows', width: 110, right: true, show: (e) => e.rows?.toLocaleString() ?? '—' },
];

function QueryText({ text, engine }: { text: string; engine: DatabaseEngine }) {
    const [open, setOpen] = useState(false);
    const copy = async () => {
        if (await copyText(text)) toast.success('Query copied');
    };
    return (
        <div className="flex w-full min-w-0 items-start gap-2">
            <button
                type="button"
                aria-expanded={open}
                title={open ? 'Collapse' : 'Show the whole query'}
                onClick={() => setOpen(!open)}
                className={cn(
                    'min-w-0 flex-1 cursor-pointer rounded-sm py-1 text-left font-mono text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                    open ? 'leading-5 [overflow-wrap:anywhere] whitespace-pre-wrap' : 'truncate',
                )}
            >
                <HighlightedQuery text={text} engine={engine} />
            </button>
            {open && (
                <button
                    type="button"
                    aria-label="Copy query"
                    title="Copy query"
                    onClick={() => void copy()}
                    className="shrink-0 cursor-pointer rounded-md p-1.5 text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                    <Copy className="size-3.5" />
                </button>
            )}
        </div>
    );
}

function Entries({
    view,
    engine,
    entries,
    rows,
    sort,
    onSort,
}: {
    view: View;
    engine: DatabaseEngine;
    /** Every row, which decides the columns so that filtering does not reshape the table. */
    entries: QueryEntry[];
    /** The rows to show, in order. */
    rows: QueryEntry[];
    sort: Sort;
    onSort: (sort: Sort) => void;
}) {
    const columns = COLUMNS.filter((column) =>
        entries.some((entry) => entry[column.key] !== null && entry[column.key] !== ''),
    );
    const width = columns.reduce((sum, column) => sum + column.width, 280);
    // Sorting and filtering move rows, so an opened query is followed by identity rather than position.
    const seen = new Map<string, number>();
    const keys = new Map(
        entries.map((entry) => {
            const id = entry.id || entry.query;
            const occurrence = seen.get(id) ?? 0;
            seen.set(id, occurrence + 1);
            return [entry, `${id}:${occurrence}`];
        }),
    );
    return (
        <DataTable
            key={`${view}:${columns.map((c) => c.key).join()}`}
            storageKey={`service-database-queries-${view}`}
            className="max-h-[max(30rem,calc(100dvh-18rem))]"
            minWidth={width}
            head={
                <>
                    <Th first>Query</Th>
                    {columns.map((column) => {
                        const { key } = column;
                        return (
                            <Th
                                key={key}
                                width={column.width}
                                align={column.right ? 'right' : undefined}
                                sorted={sort?.by === key ? sort.direction : undefined}
                                onSort={
                                    isSortKey(key)
                                        ? () =>
                                              onSort({
                                                  by: key,
                                                  direction:
                                                      sort?.by === key && sort.direction === 'desc' ? 'asc' : 'desc',
                                              })
                                        : undefined
                                }
                            >
                                {column.title}
                            </Th>
                        );
                    })}
                </>
            }
        >
            {rows.map((entry) => (
                <Tr key={keys.get(entry)}>
                    <Td first height={44}>
                        {facetMark('operation', entry.query, engine)}
                        <QueryText text={entry.query} engine={engine} />
                    </Td>
                    {columns.map((column) => (
                        <Td key={column.key} muted height={44} align={column.right ? 'right' : undefined}>
                            {(column.key === 'state' || column.key === 'user' || column.key === 'database') &&
                                facetMark(column.key, entry[column.key], engine)}
                            <span className="truncate tabular-nums">{column.show(entry)}</span>
                        </Td>
                    ))}
                </Tr>
            ))}
        </DataTable>
    );
}

/** What is running now and what has been slow, asked of the database while someone looks. */
function ContainerQueries({
    serviceId,
    container,
    engine,
    refresh,
}: {
    serviceId: number;
    container: string;
    engine: DatabaseEngine;
    /** Bumped by the page's refresh button. */
    refresh: number;
}) {
    const [view, setView] = useState<View>('active');
    const [answer, setAnswer] = useState<Answer | null>(null);
    const [failed, setFailed] = useState(false);
    /** Query text takes the right to manage the service, which a viewer does not have. */
    const [forbidden, setForbidden] = useState(false);

    const [search, setSearch] = useState('');
    const [choices, setChoices] = useState<Choices>(NO_CHOICES);
    const [sort, setSort] = useState<Sort>(null);

    const load = useCallback(
        async (signal: AbortSignal) => {
            try {
                const query = new URLSearchParams({ view, container });
                const res = await fetch(`/services/${serviceId}/database-queries?${query}`, {
                    headers: { Accept: 'application/json' },
                    signal,
                });
                if (res.status === 403) return setForbidden(true);
                if (!res.ok) throw new Error();
                setAnswer({ view, ...((await res.json()) as Omit<Answer, 'view'>) });
                setFailed(false);
            } catch {
                if (!signal.aborted) setFailed(true);
            }
        },
        [serviceId, container, view],
    );

    useEffect(() => {
        if (forbidden) return;
        const request = new AbortController();
        let busy = false;
        const run = async () => {
            if (busy) return;
            busy = true;
            await load(request.signal);
            busy = false;
        };
        void run();
        const timer =
            view === 'active'
                ? setInterval(() => {
                      if (!document.hidden) void run();
                  }, ACTIVE_POLL_MS)
                : undefined;
        return () => {
            clearInterval(timer);
            request.abort();
        };
    }, [load, view, forbidden, refresh]);

    if (forbidden) {
        return (
            <EmptyState icon={ShieldAlert} title="No access to queries">
                Seeing query text takes permission to manage this service.
            </EmptyState>
        );
    }
    const current = answer?.view === view ? answer : null;
    const answered = current?.supported && current.available && current.status === 'ok';
    const shown = answered ? current : null;
    const entries = shown?.entries ?? [];
    const { rows, menus } = filterQueries(entries, { view, engine, search, choices });
    // With no rows to say which figures the engine reports, every one a slow query can carry is offered.
    const sorts = SORTS.filter((option) =>
        entries.length > 0 ? entries.some((entry) => entry[option.id] !== null) : option.id !== 'duration_ms',
    );
    const ordered = sort
        ? [...rows].sort((a, b) => ((a[sort.by] ?? 0) - (b[sort.by] ?? 0)) * (sort.direction === 'asc' ? 1 : -1))
        : rows;
    const filtered = search !== '' || Object.values(choices).some((choice) => choice !== 'all');
    const clearFilters = () => {
        setSearch('');
        setChoices(NO_CHOICES);
    };
    // Each view has its own filters and columns; the search carries over.
    const show = (next: View) => {
        setView(next);
        setChoices(NO_CHOICES);
        setSort(null);
    };

    const message = (text: string) => (
        <p
            role="status"
            className="rounded-xl border border-dashed border-border px-4 py-10 text-center text-xs text-muted-foreground"
        >
            {text}
        </p>
    );

    const body = () => {
        if (!shown) {
            if (!current) return message(failed ? 'Queries could not be loaded.' : 'Loading queries…');
            if (!current.supported) return message('Update the server agent to see queries.');
            if (!current.available) return message('The server cannot be reached.');
            if (current.status === 'gone') return message('This container is no longer running.');
            return message(current.notice || 'The database did not answer.');
        }
        return (
            <div className="flex min-w-0 flex-col gap-2">
                {entries.length === 0 ? (
                    message(
                        view === 'top'
                            ? 'No slow queries recorded.'
                            : // An engine with no list of running queries says so in its notice.
                              shown.notice
                              ? 'No queries are running right now.'
                              : 'Only queries running right now appear here — check Slow / Top for query history.',
                    )
                ) : rows.length === 0 ? (
                    <div role="status">
                        <TableEmpty
                            icon={<Search className="size-8" strokeWidth={1.5} />}
                            title="No queries match your filters"
                            action={<ClearFilters onClick={clearFilters} />}
                        />
                    </div>
                ) : (
                    <Entries
                        view={view}
                        engine={engine}
                        entries={entries}
                        rows={ordered}
                        sort={sort}
                        onSort={setSort}
                    />
                )}
                {shown.notice && <p className="text-xs text-muted-foreground">{shown.notice}</p>}
            </div>
        );
    };

    return (
        <section aria-label="Queries" className="flex min-w-0 flex-col gap-3">
            <Toolbar>
                <SlidingGroup
                    role="group"
                    aria-label="Query view"
                    activeKey={view}
                    className="flex h-8 shrink-0 self-start rounded-lg border border-border bg-card p-0.5"
                >
                    {VIEWS.map((option) => (
                        <button
                            key={option.id}
                            type="button"
                            aria-pressed={view === option.id}
                            data-active={view === option.id}
                            onClick={() => show(option.id)}
                            className={cn(
                                'relative z-10 cursor-pointer rounded-md px-3 py-1 text-xs font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                                view === option.id ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                            )}
                        >
                            {option.label}
                        </button>
                    ))}
                </SlidingGroup>
                <ToolbarSearch value={search} onChange={setSearch} placeholder="Search queries…" clearable />
                {menus.map((menu) => (
                    <FilterMenu
                        key={menu.key}
                        title={menu.title}
                        value={menu.value}
                        options={menu.options}
                        // What the rows hold can run long, unlike the fixed sort choices.
                        searchable
                        onChange={(value) => setChoices({ ...choices, [menu.key]: value })}
                    />
                ))}
                {view === 'top' && (
                    <ToolbarMenu
                        title="Sort"
                        icon={ArrowDownWideNarrow}
                        value={sort?.by ?? 'default'}
                        active={sort !== null}
                        options={[{ id: 'default', label: 'Default order' }, ...sorts].map((option) => ({
                            value: option.id as SortKey | 'default',
                            label: option.label,
                            icon: <ArrowDownWideNarrow className="size-3.5" />,
                        }))}
                        onChange={(by) => setSort(by === 'default' ? null : { by, direction: 'desc' })}
                    />
                )}
                {filtered && <ClearFilters onClick={clearFilters} />}
            </Toolbar>
            {failed && current && (
                <p role="alert" className="text-xs text-destructive">
                    Queries could not be refreshed.
                </p>
            )}
            {body()}
        </section>
    );
}

export function DatabaseQueriesTab({ service, targets }: { service: ServiceDetail; targets: StudioTargetState[] }) {
    // The history only says which containers there are; queries themselves are asked live.
    const database = useDatabaseSource(service, targets, '1h');
    const { serviceId, container, running, refresh } = database;

    return (
        <DatabaseTabLayout service={service} database={database} title="Queries" noun="queries">
            {running && container ? (
                <ContainerQueries
                    key={`${serviceId}:${container}`}
                    serviceId={serviceId}
                    container={container}
                    engine={database.engine}
                    refresh={refresh}
                />
            ) : (
                <EmptyState icon={Database} title="Database is not running">
                    Queries are asked of the database while it runs.
                </EmptyState>
            )}
        </DatabaseTabLayout>
    );
}
