import { Database, RefreshCw, ServerOff } from 'lucide-react';
import { type ReactNode, useContext, useEffect, useState } from 'react';
import { cn } from '../../lib/utils';
import { SectionHeader, ToolbarButton } from '../ListKit';
import { STATE_DOT } from '../servers/ServerSections';
import type { MonitoringRange } from '../servers/show/MonitoringSection';
import type { LiveContainer } from '../shared/liveContainers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { SearchSelect } from '../ui/search-select';
import { ContainerStatesContext } from './containerStates';
import { type StudioTargetState, TargetIcon } from './DatabaseStudioTab';
import { EmptyState, LoadingSkeleton } from './ServiceMonitoringTab';
import { type DatabaseEngine, databaseEngine, hasInsights, type ServiceDetail } from './types';

type Engine = 'postgres' | 'mysql' | 'mariadb' | 'mongodb' | 'redis' | 'libsql' | 'unknown';
type Status = 'ok' | 'auth_failed' | 'no_credentials' | 'unreachable' | 'unsupported' | 'not_enabled' | 'gone';

export interface DatabaseSample {
    connections: number | null;
    connections_max: number | null;
    connection_limit: number | null;
    ops_rate: number | null;
    ops_max: number | null;
    read_rate: number | null;
    write_rate: number | null;
    hit_ratio: number | null;
    size_bytes: number | null;
    recorded_at: string;
}

export interface DatabaseSeries {
    name: string;
    engine: Engine;
    status: Status;
    samples: DatabaseSample[];
}

interface DatabaseHistory {
    range: MonitoringRange;
    available: boolean;
    /** `false` when the server's agent does not collect database metrics. */
    supported: boolean;
    containers: DatabaseSeries[];
}

/** The host records one sample a minute. */
const POLL_MS = 60_000;

/** What each engine reports, in its own words. */
export const ENGINES: Partial<
    Record<
        Engine,
        {
            label: string;
            throughput: string;
            split?: { title: string; unit: string };
            connections: boolean;
            connectionsNote?: string;
            hitRatio?: string;
            size: string;
        }
    >
> = {
    postgres: {
        label: 'PostgreSQL',
        throughput: 'Transactions',
        split: { title: 'Rows read / written', unit: 'rows' },
        connections: true,
        hitRatio: 'Buffer cache hit ratio',
        size: 'Database size',
    },
    mongodb: {
        label: 'MongoDB',
        throughput: 'Operations',
        split: { title: 'Reads / Writes', unit: 'ops' },
        connections: true,
        connectionsNote: 'includes the monitor',
        hitRatio: 'WiredTiger cache hit ratio',
        size: 'Data size',
    },
    redis: {
        label: 'Redis',
        throughput: 'Commands',
        connections: true,
        hitRatio: 'Keyspace hit ratio',
        size: 'Memory used',
    },
    libsql: {
        label: 'libSQL',
        throughput: 'Queries',
        split: { title: 'Rows read / written', unit: 'rows' },
        connections: false,
        size: 'Storage size',
    },
};

/** The recorded database metrics of every container of a service, polled while the tab is open. */
export function useDatabaseHistory(serviceId: number, range: MonitoringRange, refresh: number) {
    const [answer, setAnswer] = useState<{ serviceId: number; history: DatabaseHistory } | null>(null);
    const [failed, setFailed] = useState(false);
    const [loading, setLoading] = useState(false);

    useEffect(() => {
        const request = new AbortController();
        const load = async () => {
            setLoading(true);
            try {
                const res = await fetch(`/services/${serviceId}/database-metrics?range=${range}`, {
                    headers: { Accept: 'application/json' },
                    signal: request.signal,
                });
                if (!res.ok) throw new Error();
                setAnswer({ serviceId, history: (await res.json()) as DatabaseHistory });
                setFailed(false);
            } catch {
                if (!request.signal.aborted) setFailed(true);
            } finally {
                if (!request.signal.aborted) setLoading(false);
            }
        };
        void load();
        const timer = setInterval(() => {
            if (!document.hidden) void load();
        }, POLL_MS);
        return () => {
            clearInterval(timer);
            request.abort();
        };
    }, [serviceId, range, refresh]);

    // Another database's history must not be shown while this one's loads.
    return { history: answer?.serviceId === serviceId ? answer.history : null, failed, loading };
}

/** One database the tab can show. */
interface Source {
    key: string;
    name: string;
    engine: DatabaseEngine;
    /** The service whose metrics hold this database: a linked database keeps its own. */
    serviceId: number;
    /** `null` while nothing is known of its container. */
    state: string | null;
    target: StudioTargetState | null;
}

const capitalize = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);

const lastRecorded = (series: DatabaseSeries) => series.samples[series.samples.length - 1]?.recorded_at ?? '';

/** The most recently recorded one, so a replaced Swarm task does not shadow its successor. */
const newest = (series: DatabaseSeries[]) =>
    [...series].sort((a, b) => Date.parse(lastRecorded(b) || '0') - Date.parse(lastRecorded(a) || '0'))[0];

/** `4-redis-1` under compose, `4_redis.1.<task>` in a stack. */
const runsComposeService = (container: string, name: string) =>
    container.includes(`-${name}-`) || container.includes(`_${name}.`);

/** The containers of a database service: the ones that exist now, else the last one recorded. */
function ownContainers(live: LiveContainer[] | null, series: DatabaseSeries[]): string[] {
    const existing = [...(live ?? [])]
        .sort((a, b) => Number(b.state === 'running') - Number(a.state === 'running') || a.name.localeCompare(b.name))
        .map((container) => container.name);
    if (existing.length > 0) return existing;
    const last = newest(series);
    return last ? [last.name] : [];
}

function targetContainer(target: StudioTargetState, live: LiveContainer[] | null, series: DatabaseSeries[]) {
    if (target.database_service_id !== null) return newest(series)?.name;
    const replicas = live?.filter((container) => container.service === target.key) ?? [];
    const replica = replicas.find((container) => container.state === 'running') ?? replicas[0];
    return replica?.name ?? newest(series.filter((entry) => runsComposeService(entry.name, target.key)))?.name;
}

function SourcePicker({
    service,
    sources,
    value,
    onChange,
}: {
    service: ServiceDetail;
    sources: Source[];
    value: string;
    onChange: (key: string) => void;
}) {
    return (
        <SearchSelect
            aria-label="Database"
            className="h-8 w-full rounded-lg bg-card px-2.5 font-mono text-xs shadow-none sm:w-64"
            searchPlaceholder="Search databases…"
            searchable
            value={value}
            onValueChange={onChange}
            options={sources.map((source) => ({
                value: source.key,
                label: source.name,
                icon: source.target ? (
                    <TargetIcon target={source.target} />
                ) : (
                    <ServiceIcon service={service} className="size-4" />
                ),
                inlineDetail: true,
                detail: source.state ? capitalize(source.state) : undefined,
                detailIcon: source.state && (
                    <span
                        aria-hidden
                        className={cn(
                            'size-1.5 shrink-0 rounded-full',
                            STATE_DOT[source.state] ?? 'bg-muted-foreground/40',
                        )}
                    />
                ),
            }))}
        />
    );
}

/** The database a tab is showing: the service itself, or the picked one of those it runs or is wired to. */
export function useDatabaseSource(service: ServiceDetail, targets: StudioTargetState[], range: MonitoringRange) {
    const live = useContext(ContainerStatesContext);
    const [picked, setPicked] = useState('');
    const [refresh, setRefresh] = useState(0);

    const own = service.kind === 'database';
    const supported = targets.filter((target) => hasInsights(target.engine));
    const pickedTarget = supported.find((target) => target.key === picked) ?? supported[0];
    const serviceId = pickedTarget?.database_service_id ?? service.id;
    const { history, failed, loading } = useDatabaseHistory(serviceId, range, refresh);
    const recorded = history?.containers ?? [];
    const sources: Source[] = own
        ? ownContainers(live, recorded).map((name, _, names) => ({
              key: name,
              name: names.length > 1 ? name : service.name,
              engine: databaseEngine(service),
              serviceId: service.id,
              state: live ? (live.find((container) => container.name === name)?.state ?? 'removed') : null,
              target: null,
          }))
        : supported.map((target) => ({
              key: target.key,
              name: target.name,
              engine: target.engine,
              serviceId: target.database_service_id ?? service.id,
              state: target.state,
              target,
          }));
    const source = sources.find((item) => item.key === picked) ?? sources[0];
    const container = own ? source?.key : pickedTarget && targetContainer(pickedTarget, live, recorded);
    const series = recorded.find((candidate) => candidate.name === container);
    const engine = source?.engine ?? databaseEngine(service);
    const running = source ? source.state === null || source.state === 'running' : service.status === 'running';
    // A linked database runs on its own server, whatever the application is assigned to.
    const unassigned = serviceId === service.id && service.server_id === null;

    return {
        sources,
        source,
        pick: setPicked,
        serviceId,
        container,
        series,
        engine,
        running,
        unassigned,
        history,
        failed,
        loading,
        refresh,
        reload: () => setRefresh((count) => count + 1),
    };
}

/** The header, database picker, refresh button and unavailable states both database tabs share. */
export function DatabaseTabLayout({
    service,
    database,
    title,
    noun,
    controls,
    children,
}: {
    service: ServiceDetail;
    database: ReturnType<typeof useDatabaseSource>;
    title: string;
    noun: 'metrics' | 'queries';
    controls?: ReactNode;
    children: ReactNode;
}) {
    const { sources, source, engine, unassigned, history, failed, loading } = database;

    const body = () => {
        if (unassigned) {
            return (
                <EmptyState icon={ServerOff} title="No server assigned">
                    Assign a server to this service and deploy it to see database {noun}.
                </EmptyState>
            );
        }
        if (!history) return failed ? null : <LoadingSkeleton />;
        if (!history.supported) {
            return (
                <EmptyState icon={Database} title="Server agent is out of date">
                    Update the server agent to see database {noun}.
                </EmptyState>
            );
        }
        if (!history.available) {
            return (
                <EmptyState icon={ServerOff} title="Server unavailable">
                    The server cannot be reached. Database {noun} return once it is back online.
                </EmptyState>
            );
        }
        return children;
    };

    return (
        <div className="flex w-full min-w-0 flex-1 flex-col gap-5">
            <div className="flex shrink-0 flex-wrap items-end justify-between gap-x-4 gap-y-2">
                <SectionHeader title={title} description={`${ENGINES[engine]?.label ?? 'Database'} ${noun}.`} />
                {!unassigned && (
                    <div className="flex flex-wrap items-center gap-2 pb-1 max-sm:w-full sm:ml-auto">
                        {sources.length > 1 && (
                            <SourcePicker
                                service={service}
                                sources={sources}
                                value={source.key}
                                onChange={database.pick}
                            />
                        )}
                        {controls}
                        <ToolbarButton
                            icon={RefreshCw}
                            aria-label="Refresh"
                            title="Refresh"
                            disabled={loading}
                            onClick={database.reload}
                            className={cn('px-2.5', loading && '[&_svg]:animate-spin')}
                        />
                    </div>
                )}
            </div>
            {failed && (
                <p role="alert" className="text-xs text-destructive">
                    Database {noun} could not be loaded.
                </p>
            )}
            {body()}
        </div>
    );
}
