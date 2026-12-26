import { Activity, type LucideIcon, RefreshCw, ServerOff } from 'lucide-react';
import { type ReactNode, useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/utils';
import { SectionHeader, ToolbarButton } from '../ListKit';
import { formatRate } from '../servers/ServerMonitoring';
import { STATE_DOT } from '../servers/ServerSections';
import { layoutTimeline, slotMeans, slotPeaks } from '../servers/show/chartGeometry';
import {
    formatPercent,
    formatSize,
    METRIC_TONES,
    MetricCard,
    type MetricChart,
    MetricGrid,
    percentLabel,
    rateLabel,
    sizeLabel,
} from '../servers/show/MetricCharts';
import { exactTime, type MonitoringRange, RANGES, RangeSwitcher, useNow } from '../servers/show/MonitoringSection';
import { parseComposeServiceNames, pastedCompose } from '../shared/compose';
import type { LiveContainer } from '../shared/liveContainers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { memoryCap } from '../shared/serviceStats';
import { SearchSelect } from '../ui/search-select';
import { ContainerStatesContext } from './containerStates';
import type { ServiceDetail } from './types';

interface ContainerSample {
    cpu: number;
    cpu_max: number;
    mem_used: number;
    mem_limit: number;
    net_rx_rate: number;
    net_tx_rate: number;
    block_read_rate: number;
    block_write_rate: number;
    recorded_at: string;
}

interface History {
    range: MonitoringRange;
    /** `false` while the server that keeps the history cannot be reached. */
    available: boolean;
    containers: { name: string; service_id: number | null; samples: ContainerSample[] }[];
}

interface MonitoredContainer {
    name: string;
    label: string;
    samples: ContainerSample[];
    /** `null` once the container is gone, or while the server has not answered. */
    live: LiveContainer | null;
}

/** The server records one sample a minute. */
const POLL_MS = 60_000;
/** Live readings kept for the minutes that are not recorded yet. */
const LIVE_EVERY_MS = 5_000;
const LIVE_READINGS = 60;

const capitalize = (text: string) => text.charAt(0).toUpperCase() + text.slice(1);
const isRunning = (container: MonitoredContainer) => container.live?.state === 'running';

/** `app.1 (mboo42)` for a Swarm task, whose replacements reuse the slot under a new ID. */
function containerLabel(name: string, live: LiveContainer | undefined, replicated: boolean): string {
    const task = /_([^.]+\.[^.]+)\.([a-z0-9]{25})$/.exec(name);
    if (task) return `${task[1]} (${task[2].slice(0, 6)})`;
    return live?.service && !replicated ? live.service : name;
}

/** This service's recorded containers together with the ones that exist now, running ones first. */
function monitoredContainers(
    serviceId: number,
    history: History | null,
    live: LiveContainer[] | null,
): MonitoredContainer[] {
    const current = new Map((live ?? []).map((container) => [container.name, container]));
    const recorded = new Map(
        (history?.containers ?? [])
            .filter((c) => c.service_id === serviceId || (c.service_id === null && current.has(c.name)))
            .map((c) => [c.name, c.samples]),
    );
    const services = [...current.values()].map((c) => c.service);
    return [...new Set([...current.keys(), ...recorded.keys()])]
        .map((name) => {
            const container = current.get(name);
            const replicated = services.filter((service) => service === container?.service).length > 1;
            return {
                name,
                label: containerLabel(name, container, replicated),
                samples: recorded.get(name) ?? [],
                live: container ?? null,
            };
        })
        .sort(
            (a, b) =>
                Number(isRunning(b)) - Number(isRunning(a)) ||
                a.label.localeCompare(b.label, undefined, { numeric: true }),
        );
}

/** A stack's members show their compose service's product; a removed one is matched by its container name. */
function ContainerIcon({ container, service }: { container: MonitoredContainer; service: ServiceDetail }) {
    if (service.kind !== 'compose') return <ServiceIcon service={service} className="size-4" />;
    const members = parseComposeServiceNames(pastedCompose(service));
    const member = members.find((m) =>
        container.live?.service ? m.name === container.live.service : container.name.includes(`-${m.name}-`),
    );
    const name = container.live?.service ?? member?.name ?? container.label;
    return <ServiceIcon key={name} service={{ kind: 'compose', name, image: member?.image }} className="size-4" />;
}

/** Nothing while the server has not said what became of the container. */
function containerState({ live }: MonitoredContainer, reported: boolean) {
    const state = live?.state ?? (reported ? 'removed' : null);
    if (!state) return {};
    return {
        detail: capitalize(state),
        detailIcon: (
            <span
                aria-hidden
                className={cn('size-1.5 shrink-0 rounded-full', STATE_DOT[state] ?? 'bg-muted-foreground/40')}
            />
        ),
    };
}

export function EmptyState({ icon: Icon, title, children }: { icon: LucideIcon; title: string; children: ReactNode }) {
    return (
        <div
            role="status"
            className="flex flex-col items-center gap-3 rounded-xl border border-dashed border-border px-4 py-16 text-center"
        >
            <Icon className="size-6 text-muted-foreground" />
            <p className="text-sm font-medium text-foreground">{title}</p>
            <p className="max-w-md text-xs text-muted-foreground">{children}</p>
        </div>
    );
}

export function LoadingSkeleton() {
    const block = 'animate-pulse rounded-xl border border-border bg-muted motion-reduce:animate-none';
    return (
        <div role="status" aria-label="Loading metrics" className="flex flex-1 flex-col">
            <div className="grid shrink-0 grow auto-rows-fr gap-4 xl:grid-cols-2">
                {[0, 1, 2, 3].map((i) => (
                    <div key={i} className={cn(block, 'min-h-60')} />
                ))}
            </div>
        </div>
    );
}

/** Recorded samples carry the host's RAM for an unlimited container, so the live reading is preferred. */
function memoryLimit({ live, samples }: MonitoredContainer, service: ServiceDetail): number | null {
    if (live) return live.mem_limit || null;
    const latest = samples[samples.length - 1];
    return latest
        ? memoryCap(
              { cpu_percent: latest.cpu, mem_used: latest.mem_used, mem_limit: latest.mem_limit },
              service.memory_limit,
          )
        : null;
}

/** Usage of the running container since the last recorded minute; the push carries no rates. */
function useLiveReadings(live: LiveContainer | null, recordedUntil: string | undefined) {
    const [readings, setReadings] = useState<{ at: number; cpu: number; mem_used: number }[]>([]);
    const readAt = useRef(0);
    useEffect(() => {
        if (live?.cpu_percent == null || live.mem_used === null) return;
        const reading = { at: Date.now(), cpu: live.cpu_percent, mem_used: live.mem_used };
        if (reading.at - readAt.current < LIVE_EVERY_MS) return;
        readAt.current = reading.at;
        setReadings((previous) => [...previous.slice(1 - LIVE_READINGS), reading]);
    }, [live]);
    // Recorded samples replace the live readings, so the new minute takes the next one at once.
    useEffect(() => {
        readAt.current = 0;
    }, [recordedUntil]);
    return readings;
}

function ContainerCharts({
    container,
    service,
    samples,
    range,
    loading,
    available,
}: {
    container: MonitoredContainer;
    service: ServiceDetail;
    /** The container's samples for the selected range, empty until they have loaded. */
    samples: ContainerSample[];
    range: MonitoringRange;
    loading: boolean;
    available: boolean;
}) {
    const reported = useContext(ContainerStatesContext) !== null;
    // A stopped container's last sample is not its current usage.
    const latest = reported && !isRunning(container) ? undefined : container.samples[container.samples.length - 1];
    const cpu = container.live?.cpu_percent ?? latest?.cpu ?? null;
    const memory = container.live?.mem_used ?? latest?.mem_used ?? null;
    const limit = memoryLimit(container, service);
    const readings = useLiveReadings(container.live, samples[samples.length - 1]?.recorded_at);
    const clock = useNow();
    const option = RANGES.find((candidate) => candidate.id === range)!;

    const { timeline, charts } = useMemo(() => {
        const recorded = samples.map((sample) => Date.parse(sample.recorded_at));
        const recordedUntil = recorded[recorded.length - 1] ?? null;
        // Longer ranges are averaged on the server, so live readings only extend the last hour.
        const live = range === '1h' && !loading ? readings.filter(({ at }) => at > (recordedUntil ?? 0)) : [];
        const timeline = layoutTimeline({
            times: [...recorded, ...live.map(({ at }) => at)],
            recordedUntil,
            now: clock,
            span: option.ms,
            period: option.period,
            open: range === '1h',
        });
        const means = (value: (sample: ContainerSample) => number) => slotMeans(timeline, samples.map(value));
        return {
            timeline,
            charts: {
                cpu: {
                    form: 'columns',
                    values: slotMeans(
                        timeline,
                        [...samples, ...live].map((s) => s.cpu),
                    ),
                    // One-minute readings are their own peak.
                    peaks:
                        range === '1h'
                            ? undefined
                            : slotPeaks(
                                  timeline,
                                  samples.map((s) => s.cpu_max),
                              ),
                    floor: 0.4,
                },
                memory: {
                    form: 'level',
                    values: slotMeans(
                        timeline,
                        [...samples, ...live].map((s) => s.mem_used),
                    ),
                    capacity: limit,
                },
                network: {
                    form: 'flow',
                    values: means((s) => s.net_rx_rate),
                    opposite: means((s) => s.net_tx_rate),
                    labels: ['RX', 'TX'],
                },
                disk: {
                    form: 'flow',
                    values: means((s) => s.block_read_rate),
                    opposite: means((s) => s.block_write_rate),
                    labels: ['Read', 'Write'],
                },
            } satisfies Record<string, MetricChart>,
        };
    }, [samples, readings, limit, clock, option, range, loading]);

    const shared = {
        timeline,
        range: option,
        loading,
        empty: available ? `No samples in the last ${range}` : 'History unavailable while the server is offline',
    };

    return (
        <MetricGrid charts={[charts.cpu, charts.memory, charts.network, charts.disk]}>
            <MetricCard
                {...shared}
                title="CPU"
                tone={METRIC_TONES.cpu}
                chart={charts.cpu}
                reading={[cpu]}
                format={formatPercent}
                label={percentLabel}
                capacity={100}
                note={(_, slot) => {
                    const peak = slot === null ? null : charts.cpu.peaks?.[slot];
                    return peak == null ? '100% is one core' : `average, peak ${formatPercent(peak)}`;
                }}
            />
            <MetricCard
                {...shared}
                title="Memory"
                tone={METRIC_TONES.memory}
                chart={charts.memory}
                reading={[memory]}
                format={formatSize}
                label={sizeLabel}
                capacity={limit}
                note={(value) => {
                    if (!limit) return undefined;
                    return value === null
                        ? `Limit ${formatSize(limit)}`
                        : `${formatPercent((value / limit) * 100)} of ${formatSize(limit)}`;
                }}
            />
            <MetricCard
                {...shared}
                title="Network"
                tone={METRIC_TONES.network}
                chart={charts.network}
                reading={[latest?.net_rx_rate ?? null, latest?.net_tx_rate ?? null]}
                format={formatRate}
                label={rateLabel}
            />
            <MetricCard
                {...shared}
                title="Disk I/O"
                tone={METRIC_TONES.disk}
                chart={charts.disk}
                reading={[latest?.block_read_rate ?? null, latest?.block_write_rate ?? null]}
                format={formatRate}
                label={rateLabel}
            />
        </MetricGrid>
    );
}

/** The history of each server the service runs on, as one; a server that cannot answer adds nothing. */
async function loadHistory(serverIds: number[], range: MonitoringRange, signal: AbortSignal): Promise<History> {
    const answers = await Promise.allSettled(
        serverIds.map(async (id) => {
            const res = await fetch(`/servers/${id}/container-metrics?range=${range}`, {
                headers: { Accept: 'application/json' },
                signal,
            });
            if (!res.ok) throw new Error();
            return (await res.json()) as History;
        }),
    );
    const read = answers.flatMap((answer) => (answer.status === 'fulfilled' ? [answer.value] : []));
    if (read.length === 0) throw new Error();
    return {
        range,
        available: read.some((history) => history.available),
        containers: read.flatMap((history) => history.containers),
    };
}

export function ServiceMonitoringTab({
    service,
    serverIds,
}: {
    service: ServiceDetail;
    /** Where the service's containers run, when that is not just its own server. */
    serverIds?: number[];
}) {
    const live = useContext(ContainerStatesContext);
    const [range, setRange] = useState<MonitoringRange>('1h');
    const [history, setHistory] = useState<History | null>(null);
    const [loading, setLoading] = useState(false);
    const [error, setError] = useState('');
    const [selected, setSelected] = useState('');
    const inFlight = useRef<AbortController | null>(null);
    const serverId = service.server_id;
    const sources = (serverIds?.length ? serverIds : serverId === null ? [] : [serverId]).join(',');

    const load = useCallback(async () => {
        if (!sources) return;
        // A slow response for an earlier range must not overwrite a newer one.
        inFlight.current?.abort();
        const request = new AbortController();
        inFlight.current = request;
        setLoading(true);
        try {
            const data = await loadHistory(sources.split(',').map(Number), range, request.signal);
            if (request.signal.aborted) return;
            setHistory(data);
            setError('');
        } catch {
            if (!request.signal.aborted) setError('Metrics could not be loaded.');
        } finally {
            if (inFlight.current === request) setLoading(false);
        }
    }, [sources, range]);

    useEffect(() => {
        void load();
        const timer = setInterval(() => {
            if (!document.hidden) void load();
        }, POLL_MS);
        return () => {
            clearInterval(timer);
            inFlight.current?.abort();
        };
    }, [load]);

    const containers = useMemo(() => monitoredContainers(service.id, history, live), [service.id, history, live]);
    const container = containers.find((c) => c.name === selected) ?? containers[0];
    // Samples of the previous range would be drawn on the wrong time axis.
    const current = history?.range === range ? history : null;
    const offline = history?.available === false;

    const body = () => {
        if (serverId === null) {
            return (
                <EmptyState icon={ServerOff} title="No server assigned">
                    Assign a server to this service and deploy it to start recording metrics.
                </EmptyState>
            );
        }
        if (!history) return error ? null : <LoadingSkeleton />;
        if (!container) {
            return offline ? (
                <EmptyState icon={ServerOff} title="Server unavailable">
                    The server keeps this history and cannot be reached. Metrics return once it is back online.
                </EmptyState>
            ) : (
                <EmptyState icon={Activity} title={`No metrics in the last ${range}`}>
                    One sample a minute is recorded while the service has a running container.
                </EmptyState>
            );
        }
        return (
            <div className="flex min-w-0 flex-1 flex-col gap-4">
                {offline && (
                    <p role="status" className="text-xs text-warning">
                        The server cannot be reached, so its recorded history is unavailable.
                    </p>
                )}
                {!live && container.samples.length > 0 && (
                    <p className="text-xs text-muted-foreground tabular-nums">
                        Recorded {exactTime(Date.parse(container.samples[container.samples.length - 1].recorded_at))}
                    </p>
                )}
                <ContainerCharts
                    key={container.name}
                    container={container}
                    service={service}
                    samples={current ? container.samples : []}
                    range={range}
                    loading={!current && !error}
                    available={!offline}
                />
            </div>
        );
    };

    return (
        <div className="flex w-full min-w-0 flex-1 flex-col gap-5">
            <div className="flex shrink-0 flex-wrap items-end justify-between gap-x-4 gap-y-2">
                <SectionHeader title="Monitoring" description="Container resource usage and metrics history." />
                {serverId !== null && (
                    <div className="flex flex-wrap items-center gap-2 pb-1 max-sm:w-full sm:ml-auto">
                        {history && containers.length > 1 && (
                            <SearchSelect
                                aria-label="Container"
                                className="h-8 w-full rounded-lg bg-card px-2.5 font-mono text-xs shadow-none sm:w-48"
                                searchPlaceholder="Search containers…"
                                searchable
                                value={container.name}
                                onValueChange={setSelected}
                                options={containers.map((c) => ({
                                    value: c.name,
                                    label: c.label,
                                    icon: <ContainerIcon container={c} service={service} />,
                                    inlineDetail: true,
                                    ...containerState(c, live !== null),
                                }))}
                            />
                        )}
                        <RangeSwitcher
                            range={range}
                            onChange={setRange}
                            className="h-8 items-center bg-card max-sm:[&_button]:px-2"
                        />
                        <ToolbarButton
                            icon={RefreshCw}
                            aria-label="Refresh"
                            title="Refresh"
                            disabled={loading}
                            onClick={() => void load()}
                            className={cn('px-2.5', loading && '[&_svg]:animate-spin')}
                        />
                    </div>
                )}
            </div>
            {error && (
                <p role="alert" className="text-xs text-destructive">
                    {error}
                </p>
            )}
            {body()}
        </div>
    );
}
