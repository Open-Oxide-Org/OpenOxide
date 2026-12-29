import { Head, Link, router, usePage, usePoll } from '@inertiajs/react';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { formatRate, type MetricSample, percentOf } from '../components/servers/ServerMonitoring';
import { layoutTimeline, slotMeans } from '../components/servers/show/chartGeometry';
import {
    formatPercent,
    formatSize,
    METRIC_TONES,
    type MetricChart,
    MetricCard,
    MetricGrid,
    percentLabel,
    rateLabel,
    sizeLabel,
} from '../components/servers/show/MetricCharts';
import { RANGES, useNow } from '../components/servers/show/MonitoringSection';
import { ServerOptionIcon } from '../components/OsLogo';
import { DotLabel, type DotTone } from '../components/servers/swarmShared';
import { ServiceIcon, type ServiceIconSource } from '../components/shared/ServiceIcon';
import { formatContainerMemory, formatCpu } from '../components/shared/serviceStats';
import { Button } from '../components/ui/button';
import { SearchSelect } from '../components/ui/search-select';
import { DataTable, Td, Th, Tr } from '../components/ui/table';
import type { WorkspaceSharedProps } from '../components/workspace/settings-shared';
import { deploymentTone, formatDuration, formatWhen, fullDate, TONE_STYLE } from '../lib/deployment-format';
import { revealScrollbar } from '../lib/revealScrollbar';
import { cn } from '../lib/utils';
import { shownStatus } from '../lib/servers';
import { runsOnCluster, useLiveContainers } from '../components/shared/liveContainers';
import { useLiveServerMetrics } from '../hooks/useLiveServerMetrics';
import { useLiveUpdates } from '../hooks/useLiveUpdates';
import type { AgentMetrics, AgentStatus } from '../types/agent';

interface OverviewServer {
    id: number;
    name: string;
    host: string;
    os_info: string | null;
    status: 'pending' | 'online' | 'offline';
    cpu_percent: number | null;
    mem_used: number | null;
    mem_total: number | null;
    disk_percent: number | null;
    transport?: 'auto' | 'agent' | 'ssh';
    agent_version?: string | null;
    agent_status?: AgentStatus;
}

interface OverviewProject {
    id: number;
    name: string;
}

interface OverviewService extends ServiceIconSource {
    id: number;
    project_id: number;
    server_id: number | null;
    deploy_mode: string;
    compose_type: string | null;
    name: string;
    status: 'idle' | 'building' | 'running' | 'failed' | 'stopped';
    server_status: OverviewServer['status'] | null;
    domain: { host: string; https: boolean } | null;
    cpu_percent: number | null;
    mem_used: number | null;
}

interface OverviewDeployment {
    id: number;
    status: string;
    commit_sha: string | null;
    created_at: string;
    started_at: string | null;
    finished_at: string | null;
    service?: (ServiceIconSource & { name: string }) | null;
}

/** Start times of the last 14 days' deployments, all and by outcome. */
interface Activity {
    all: string[];
    succeeded: string[];
    failed: string[];
}

interface Props {
    servers: OverviewServer[];
    selectedServer: number | null;
    history: MetricSample[];
    projects: OverviewProject[];
    services: OverviewService[];
    environmentCount: number;
    deployments: OverviewDeployment[];
    activity: Activity;
}

/** A pushed reading joins the chart this often, as recorded history does. */
const SAMPLE_EVERY_MS = 60_000;
const HISTORY_POINTS = 60;
/** How often the live figures are read again while nothing pushes them. */
const POLL_MS = 15_000;
const LIVE_PROPS = ['servers', 'services', 'selectedServer', 'history'];
const LISTED_PROJECTS = 3;
const ACTIVITY_DAYS = 14;
const DAY_MS = 86_400_000;
/** Height of one timeline row, matching `min-h-13`. */
const ROW_PX = 52;
/** Timeline rows the rail shows at least; a taller window fits more. */
const LISTED_ROWS = 3;
const SERVICE_CELL_PX = 36;
const WARN_PERCENT = 75;
const CRITICAL_PERCENT = 90;

const FOCUS = 'outline-none focus-visible:ring-2 focus-visible:ring-ring/50';
const SURFACE = 'rounded-2xl border border-border/70 bg-card';
const LINK = cn('rounded-sm text-xs text-muted-foreground transition-colors hover:text-foreground', FOCUS);

const SERVER_STATUS: Record<OverviewServer['status'], { label: string; dot: string }> = {
    online: { label: 'Online', dot: 'bg-emerald-500' },
    offline: { label: 'Offline', dot: 'bg-rose-500' },
    pending: { label: 'Pending', dot: 'bg-amber-500' },
};

/** What needs attention leads the grid. */
const SERVICE_STATUS: Record<OverviewService['status'], { order: number; tone: DotTone; label: string }> = {
    failed: { order: 0, tone: 'danger', label: 'Failed' },
    building: { order: 1, tone: 'warning', label: 'Building' },
    running: { order: 2, tone: 'success', label: 'Running' },
    stopped: { order: 3, tone: 'danger', label: 'Stopped' },
    idle: { order: 4, tone: 'muted', label: 'Idle' },
};

/** A service on an unreachable server cannot be vouched for, whatever its last recorded state. */
const serviceState = (service: OverviewService) =>
    service.status === 'running' && service.server_status === 'offline'
        ? ({ tone: 'muted', label: 'Unknown' } as const)
        : SERVICE_STATUS[service.status];

const count = (n: number, noun: string) => `${n} ${noun}${n === 1 ? '' : 's'}`;

function Figure({
    href,
    label,
    value,
    total,
    note,
}: {
    href: string;
    label: string;
    value: ReactNode;
    total?: number;
    note: string;
}) {
    return (
        <Link prefetch href={href} className={cn('group min-w-0 rounded-md', FOCUS)}>
            <span className="block text-xs text-muted-foreground transition-colors group-hover:text-foreground">
                {label}
            </span>
            <span className="mt-0.5 block text-2xl/8 font-semibold tracking-[-0.03em] text-foreground tabular-nums">
                {value}
                {total !== undefined && <span className="font-normal text-muted-foreground/60">/{total}</span>}
            </span>
            <span className="block truncate text-[11px] text-muted-foreground">{note}</span>
        </Link>
    );
}

function Heading({
    title,
    note,
    control,
    children,
}: {
    title: string;
    note?: ReactNode;
    /** Sits beside the title, apart from the trailing links. */
    control?: ReactNode;
    children?: ReactNode;
}) {
    return (
        <div className="flex h-8 shrink-0 items-center justify-between gap-4 max-sm:h-auto max-sm:min-h-8 max-sm:flex-wrap max-sm:gap-y-1">
            <div className="flex min-w-0 items-center gap-3">
                <h2 className="flex items-baseline gap-2 text-[13px] font-medium text-foreground">
                    {title}
                    {note && <span className="text-xs font-normal text-muted-foreground tabular-nums">{note}</span>}
                </h2>
                {control}
            </div>
            {children}
        </div>
    );
}

function Empty({ children, href, action }: { children: ReactNode; href: string; action: string }) {
    return (
        <div className={cn(SURFACE, 'flex flex-1 flex-col items-center justify-center gap-3 px-4 py-8 text-center')}>
            <p className="text-xs text-muted-foreground">{children}</p>
            <Button variant="outline" size="sm" onClick={() => router.visit(href)}>
                {action}
            </Button>
        </div>
    );
}

/** The last hour of one server, drawn with the server page's own Monitoring cards. */
function Infrastructure({ server, history }: { server: OverviewServer; history: MetricSample[] }) {
    const clock = useNow();
    const option = RANGES[0];
    const live = server.status !== 'offline';
    const latest = history.at(-1);
    const memTotal = server.mem_total ?? latest?.mem_total ?? null;

    const times = history.map((sample) => Date.parse(sample.recorded_at));
    // Pushed readings carry no peak; they fill the minute that has not been recorded yet.
    const recorded = history.findLastIndex((sample) => sample.cpu_max !== undefined);
    const timeline = layoutTimeline({
        times,
        recordedUntil: recorded < 0 ? null : times[recorded],
        now: clock,
        span: option.ms,
        period: option.period,
        open: true,
    });
    const means = (value: (sample: MetricSample) => number | null | undefined) =>
        slotMeans(timeline, history.map(value));
    // SSH samples never read the counters, so their zero rates are not traffic.
    const rx = (sample: MetricSample) => (sample.net_rx ? sample.net_rx_rate : null);
    const tx = (sample: MetricSample) => (sample.net_tx ? sample.net_tx_rate : null);
    const current = (rate: typeof rx) => (live ? (history.map(rate).findLast((value) => value != null) ?? null) : null);

    const charts = {
        cpu: { form: 'columns', values: means((s) => s.cpu_percent), floor: 10, ceiling: 100 },
        memory: { form: 'level', values: means((s) => (s.mem_total > 0 ? s.mem_used : null)), capacity: memTotal },
        network: { form: 'flow', values: means(rx), opposite: means(tx), labels: ['RX', 'TX'] },
    } satisfies Record<string, MetricChart>;

    const shared = {
        timeline,
        range: option,
        loading: false,
        empty: !live
            ? 'History unavailable while the server is offline'
            : history.length
              ? 'No samples in the last 1h'
              : 'Waiting for the first sample',
    };
    const shareOf = (total: number | null) => (value: number | null) => {
        if (!total) return undefined;
        const share = value === null ? null : percentOf(value, total);
        return share === null ? `of ${formatSize(total)}` : `${formatPercent(share)} of ${formatSize(total)}`;
    };

    return (
        <MetricGrid charts={[charts.cpu, charts.memory]}>
            {/*
              The grid is two columns wide on the server page; here one row holds all three. Their headers
              wrap, as the cards are narrower than the server page's.
            */}
            <div className="grid gap-4 lg:grid-cols-3 xl:col-span-2 [&_header]:flex-wrap">
                <MetricCard
                    {...shared}
                    title="CPU"
                    tone={METRIC_TONES.cpu}
                    chart={charts.cpu}
                    reading={[live ? server.cpu_percent : null]}
                    format={formatPercent}
                    label={percentLabel}
                    capacity={100}
                    note={() => 'of all cores'}
                />
                <MetricCard
                    {...shared}
                    title="Memory"
                    tone={METRIC_TONES.memory}
                    chart={charts.memory}
                    reading={[live ? server.mem_used : null]}
                    format={formatSize}
                    label={sizeLabel}
                    capacity={memTotal}
                    note={shareOf(memTotal)}
                />
                <MetricCard
                    {...shared}
                    title="Network"
                    tone={METRIC_TONES.network}
                    chart={charts.network}
                    reading={[current(rx), current(tx)]}
                    format={formatRate}
                    label={rateLabel}
                />
            </div>
        </MetricGrid>
    );
}

/** The server's OS logo, badged with its status. */
function ServerMark({ server }: { server: OverviewServer }) {
    return (
        <span className="relative flex" title={SERVER_STATUS[server.status].label}>
            <ServerOptionIcon server={server} />
            <span
                aria-hidden="true"
                className={cn(
                    'absolute -right-0.5 -bottom-0.5 size-1.5 rounded-full ring-2 ring-background',
                    SERVER_STATUS[server.status].dot,
                )}
            />
        </span>
    );
}

/** Which server the charts follow. A lone server is only named, as there is nothing to switch to. */
function ServerSwitcher({ servers, selected }: { servers: OverviewServer[]; selected: OverviewServer }) {
    const label = `Server: ${selected.name}, ${SERVER_STATUS[selected.status].label}`;

    if (servers.length === 1) {
        return (
            <span
                role="group"
                aria-label={label}
                className="flex min-w-0 items-center gap-[7px] text-[13px] text-muted-foreground"
            >
                <ServerMark server={selected} />
                <span className="truncate">{selected.name}</span>
            </span>
        );
    }

    return (
        <SearchSelect
            variant="toolbar"
            aria-label={label}
            className="h-7 min-w-0 shrink rounded-md border-transparent bg-transparent px-2 font-normal hover:border-transparent hover:bg-muted data-popup-open:border-transparent data-popup-open:bg-muted"
            searchPlaceholder="Search servers…"
            emptyText="No servers match."
            value={String(selected.id)}
            onValueChange={(id) =>
                router.get(
                    '/overview',
                    { server: id },
                    { only: LIVE_PROPS, preserveState: true, preserveScroll: true, replace: true },
                )
            }
            options={servers.map((server) => ({
                value: String(server.id),
                label: server.name,
                detail:
                    server.status === 'online' ? server.host : `${SERVER_STATUS[server.status].label} · ${server.host}`,
                icon: <ServerMark server={server} />,
            }))}
        />
    );
}

function ServiceRow({ service, project }: { service: OverviewService; project?: string }) {
    const state = serviceState(service);
    const href = `/services/${service.id}`;
    const url = service.domain && `${service.domain.https ? 'https' : 'http'}://${service.domain.host}`;
    const tint = service.status === 'failed' && 'bg-danger-bg';
    const cell = { height: SERVICE_CELL_PX, className: cn(tint) };
    const wideCell = { ...cell, className: cn('max-sm:hidden', tint) };

    return (
        <Tr onClick={() => router.visit(href)}>
            <Td first {...cell}>
                <ServiceIcon service={service} className="size-4 shrink-0" />
                {/* The row click is pointer only; this link serves the keyboard and new tabs. */}
                <Link
                    href={href}
                    onClick={(event) => event.stopPropagation()}
                    className={cn('truncate rounded-sm font-medium text-foreground', FOCUS)}
                >
                    {service.name}
                </Link>
                <span className="hidden truncate text-[11px] text-muted-foreground 2xl:block">{project}</span>
            </Td>
            <Td {...cell}>
                <DotLabel tone={state.tone}>{state.label}</DotLabel>
            </Td>
            <Td muted {...wideCell}>
                {url ? (
                    <a
                        href={url}
                        target="_blank"
                        rel="noreferrer"
                        onClick={(event) => event.stopPropagation()}
                        className={cn('truncate rounded-sm hover:text-foreground hover:underline', FOCUS)}
                    >
                        {service.domain!.host}
                    </a>
                ) : (
                    <span className="text-muted-foreground/50">—</span>
                )}
            </Td>
            <Td muted align="right" {...wideCell}>
                {service.cpu_percent === null ? '—' : formatCpu(service.cpu_percent)}
            </Td>
            <Td muted align="right" {...cell}>
                {service.mem_used === null ? '—' : formatContainerMemory(service.mem_used, 0)}
            </Td>
        </Tr>
    );
}

/** One row per service, so any count reads the same; a long list scrolls inside the card. */
function ServiceTable({ services, names }: { services: OverviewService[]; names: Map<number, string> }) {
    return (
        <div className="scrollbar-while-scrolling flex h-full flex-col" onScrollCapture={revealScrollbar}>
            <DataTable
                storageKey="overview-service-list"
                minWidth={0}
                head={
                    <>
                        <Th first>Service</Th>
                        <Th width={104}>Status</Th>
                        <Th className="w-[32%] max-sm:hidden">Domain</Th>
                        <Th width={80} align="right" className="max-sm:hidden">
                            CPU
                        </Th>
                        <Th width={112} align="right">
                            Memory
                        </Th>
                    </>
                }
            >
                {services.map((service) => (
                    <ServiceRow key={service.id} service={service} project={names.get(service.project_id)} />
                ))}
            </DataTable>
        </div>
    );
}

/** Deployments per day in the viewer's time zone, oldest first. */
function dailyActivity({ all, succeeded, failed }: Activity) {
    const today = new Date();
    return Array.from({ length: ACTIVITY_DAYS }, (_, index) => {
        const day = new Date(today.getFullYear(), today.getMonth(), today.getDate() - (ACTIVITY_DAYS - 1 - index));
        const key = day.toDateString();
        const on = (times: string[]) => times.filter((time) => new Date(time).toDateString() === key).length;
        const total = on(all);
        const ok = on(succeeded);
        const bad = on(failed);
        return {
            label: day.toLocaleDateString(undefined, { day: 'numeric', month: 'short' }),
            total,
            ok,
            bad,
            other: total - ok - bad,
        };
    });
}

function ActivityChart({ activity }: { activity: Activity }) {
    const days = dailyActivity(activity);
    const peak = Math.max(1, ...days.map((day) => day.total));
    const sum = (key: 'total' | 'ok' | 'bad') => days.reduce((all, day) => all + day[key], 0);

    return (
        <div className="shrink-0 border-b border-border/70 px-4 pt-3 pb-2.5">
            <div className="flex flex-wrap items-baseline justify-between gap-x-3 text-[11px] text-muted-foreground tabular-nums">
                <span>
                    <span className="mr-1 text-xl font-semibold tracking-[-0.02em] text-foreground">
                        {sum('total')}
                    </span>
                    in 14 days
                </span>
                <span className="flex gap-3">
                    <DotLabel tone="success">{sum('ok')} ok</DotLabel>
                    <DotLabel tone="danger">{sum('bad')} failed</DotLabel>
                </span>
            </div>
            <div
                role="img"
                aria-label={`Deployments per day: ${days.map((d) => `${d.label} ${d.total}`).join(', ')}`}
                className="mt-3 flex h-20 items-stretch border-b border-border [@media(min-height:900px)]:h-24"
            >
                {days.map((day) => (
                    <span
                        key={day.label}
                        title={`${day.label}: ${day.ok} succeeded, ${day.bad} failed${day.other ? `, ${day.other} other` : ''}`}
                        className="flex min-w-0 flex-1 flex-col items-center justify-end rounded-t-md px-0.5 transition-colors hover:bg-muted/70"
                    >
                        {day.total > 0 && (
                            <span
                                className="flex w-full max-w-4 flex-col gap-0.5 overflow-hidden rounded-t-sm"
                                style={{ height: `${Math.max(5, (day.total / peak) * 100)}%` }}
                            >
                                {(
                                    [
                                        ['bg-danger-solid', day.bad],
                                        ['bg-foreground/25', day.other],
                                        ['bg-success-solid', day.ok],
                                    ] as const
                                ).map(
                                    ([tone, value]) =>
                                        value > 0 && <span key={tone} className={tone} style={{ flexGrow: value }} />,
                                )}
                            </span>
                        )}
                    </span>
                ))}
            </div>
            <div className="mt-1.5 flex justify-between text-[10px] text-muted-foreground">
                <span>{days[0].label}</span>
                <span>Today</span>
            </div>
        </div>
    );
}

/** As many whole timeline rows as the rail has room for. */
function Timeline({ deployments }: { deployments: OverviewDeployment[] }) {
    const box = useRef<HTMLDivElement>(null);
    const [fit, setFit] = useState(LISTED_ROWS);
    useEffect(() => {
        const observer = new ResizeObserver(([entry]) => setFit(Math.floor(entry.contentRect.height / ROW_PX)));
        observer.observe(box.current!);
        return () => observer.disconnect();
    }, []);
    const shown = deployments.slice(0, Math.max(fit, LISTED_ROWS));

    return (
        <div
            ref={box}
            className="relative flex-1"
            style={{ minHeight: Math.min(deployments.length, LISTED_ROWS) * ROW_PX }}
        >
            <ol className="absolute inset-0 flex flex-col overflow-hidden">
                {shown.map((deployment, index) => {
                    const tone = deploymentTone(deployment.status);
                    const style = TONE_STYLE[tone];
                    const detail = [
                        formatWhen(deployment.created_at),
                        deployment.finished_at && formatDuration(deployment.started_at, deployment.finished_at),
                        deployment.commit_sha?.slice(0, 7),
                    ].filter(Boolean);
                    return (
                        <li key={deployment.id} className="max-h-16 min-h-13 flex-1">
                            <Link
                                href={`/deployments/${deployment.id}`}
                                title={fullDate(deployment.created_at)}
                                className={cn(
                                    'flex h-full min-w-0 items-stretch gap-3 px-4 transition-colors hover:bg-muted/40',
                                    FOCUS,
                                )}
                            >
                                <span aria-hidden="true" className="flex w-2 shrink-0 flex-col items-center">
                                    <span className={cn('w-px flex-1', index > 0 && 'bg-border')} />
                                    <span
                                        className={cn(
                                            'my-1 size-2 shrink-0 rounded-full',
                                            style.dot,
                                            style.pulse && 'animate-pulse',
                                        )}
                                    />
                                    <span className={cn('w-px flex-1', index < shown.length - 1 && 'bg-border')} />
                                </span>
                                <span className="flex min-w-0 flex-1 flex-col justify-center">
                                    <span className="truncate text-[13px]/5 font-medium text-foreground">
                                        {deployment.service?.name ?? `#${deployment.id}`}
                                    </span>
                                    <span className="truncate text-[11px]/4 text-muted-foreground tabular-nums">
                                        {detail.join(' · ')}
                                    </span>
                                </span>
                                {/* Success is the norm, so only the exceptions spell their state out. */}
                                <span
                                    className={cn(
                                        'self-center text-xs text-muted-foreground',
                                        tone === 'success' && 'sr-only',
                                    )}
                                >
                                    {style.label}
                                </span>
                            </Link>
                        </li>
                    );
                })}
            </ol>
        </div>
    );
}

/** Traffic rates between two readings; none where a counter was not read or has restarted. */
function trafficRates(previous: MetricSample | undefined, next: MetricSample) {
    const seconds = previous ? (Date.parse(next.recorded_at) - Date.parse(previous.recorded_at)) / 1000 : 0;
    const rate = (before = 0, after = 0) =>
        seconds > 0 && before > 0 && after >= before ? (after - before) / seconds : undefined;
    return { net_rx_rate: rate(previous?.net_rx, next.net_rx), net_tx_rate: rate(previous?.net_tx, next.net_tx) };
}

/** The recorded last hour, extended with what the server has pushed since. */
function useExtendedHistory(serverId: number | null, history: MetricSample[], metrics: AgentMetrics | null) {
    const [pushed, setPushed] = useState<{ serverId: number | null; samples: MetricSample[] }>({
        serverId,
        samples: [],
    });
    useEffect(() => {
        if (!metrics) return;
        setPushed((previous) => {
            const samples = previous.serverId === serverId ? previous.samples : [];
            const last = samples.at(-1) ?? history.at(-1);
            if (last && Date.now() - Date.parse(last.recorded_at) < SAMPLE_EVERY_MS) return previous;
            const sample = { ...metrics, recorded_at: new Date().toISOString() };
            return {
                serverId,
                samples: [...samples.slice(1 - HISTORY_POINTS), { ...sample, ...trafficRates(last, sample) }],
            };
        });
    }, [serverId, history, metrics]);

    const newest = history.length ? Date.parse(history[history.length - 1].recorded_at) : 0;
    const added = pushed.serverId === serverId ? pushed.samples : [];
    return [...history, ...added.filter((sample) => Date.parse(sample.recorded_at) > newest)].slice(-HISTORY_POINTS);
}

export default function Overview({
    servers: listed,
    selectedServer,
    history: recorded,
    projects,
    services: listedServices,
    environmentCount,
    deployments,
    activity,
}: Props) {
    const workspace = usePage<WorkspaceSharedProps>().props.auth.workspaces.active;
    const live = useLiveUpdates();
    const { start, stop } = usePoll(POLL_MS, { only: LIVE_PROPS }, { autoStart: false });
    useEffect(() => {
        if (!live) start();
        return stop;
    }, [live, start, stop]);

    const { metricsFor, feeds: metricFeeds } = useLiveServerMetrics(
        listed.map((server) => server.id),
        { statusProp: 'servers' },
    );
    const {
        containersFor,
        usageFor,
        feeds: containerFeeds,
    } = useLiveContainers(
        // An offline server pushes nothing, so watching it would only fall back to asking it.
        listedServices.map((service) => (service.server_status === 'offline' ? null : service.server_id)),
        listedServices.filter(runsOnCluster).map((service) => service.id),
    );
    const history = useExtendedHistory(selectedServer, recorded, metricsFor(selectedServer));
    const servers = listed.map((server) => {
        const metrics = metricsFor(server.id);
        return {
            ...server,
            status: shownStatus(server),
            ...(metrics && {
                cpu_percent: metrics.cpu_percent,
                mem_used: metrics.mem_used,
                mem_total: metrics.mem_total,
                disk_percent: percentOf(metrics.disk_used, metrics.disk_total) ?? server.disk_percent,
            }),
        };
    });
    const services = listedServices.map((service) => {
        // Once its containers report, no usage means none is running, not that the last figure holds.
        if (!containersFor(service)) return service;
        const usage = usageFor(service);
        return { ...service, cpu_percent: usage?.cpu_percent ?? null, mem_used: usage?.mem_used ?? null };
    });
    const offline = servers.filter((server) => server.status === 'offline');
    const online = servers.filter((server) => server.status === 'online').length;
    const failed = services.filter((service) => service.status === 'failed');
    const running = services.filter((service) => serviceState(service) === SERVICE_STATUS.running).length;
    const selected = servers.find((server) => server.id === selectedServer);
    const names = new Map(projects.map((project) => [project.id, project.name]));
    const ranked = [...services].sort(
        (a, b) => SERVICE_STATUS[a.status].order - SERVICE_STATUS[b.status].order || a.name.localeCompare(b.name),
    );

    const since = Date.now() - 7 * DAY_MS;
    const recent = (times: string[]) => times.filter((time) => new Date(time).getTime() > since).length;
    const week = recent(activity.all);
    const finished = recent(activity.succeeded) + recent(activity.failed);
    const today = activity.all.filter((time) => new Date(time).getTime() > Date.now() - DAY_MS).length;

    const problems = [
        ...offline.map((server) => ({ href: `/servers/${server.id}`, text: `${server.name} is offline` })),
        ...failed.map((service) => ({ href: `/services/${service.id}`, text: `${service.name} failed` })),
    ];
    const headline =
        problems.length > 0
            ? `${problems.length === 1 ? '1 thing needs' : `${problems.length} things need`} attention`
            : servers.length === 0 && services.length === 0
              ? 'Ready when you are'
              : 'All systems operational';
    const beacon =
        problems.length > 0 ? 'bg-rose-500' : servers.length > 0 ? 'bg-emerald-500' : 'bg-muted-foreground/40';

    return (
        <>
            <Head title="Overview" />
            {metricFeeds}
            {containerFeeds}
            <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-4 overflow-y-auto">
                <header className="flex shrink-0 flex-col gap-4 xl:flex-row xl:items-end xl:justify-between">
                    <div className="min-w-0">
                        <p className="truncate text-xs text-muted-foreground">{workspace.name}</p>
                        <h1 className="mt-1 flex items-center gap-3 text-[28px]/9 font-semibold tracking-[-0.03em] text-foreground">
                            <span aria-hidden="true" className="relative flex size-2.5 shrink-0">
                                <span
                                    className={cn(
                                        'absolute inset-0 animate-ping rounded-full opacity-50 motion-reduce:hidden',
                                        beacon,
                                    )}
                                />
                                <span className={cn('relative size-2.5 rounded-full', beacon)} />
                            </span>
                            {headline}
                        </h1>
                        <p className="mt-1 flex flex-wrap gap-x-3 text-xs text-muted-foreground">
                            {problems.length === 0 ? (
                                <span>
                                    {count(services.length, 'service')} across {count(projects.length, 'project')}
                                </span>
                            ) : (
                                problems.slice(0, 4).map((problem) => (
                                    <Link
                                        key={problem.href}
                                        href={problem.href}
                                        className={cn(
                                            'rounded-sm text-danger underline-offset-2 hover:underline',
                                            FOCUS,
                                        )}
                                    >
                                        {problem.text} →
                                    </Link>
                                ))
                            )}
                            {problems.length > 4 && <span>+{problems.length - 4} more</span>}
                        </p>
                    </div>

                    <div className="flex items-end gap-6">
                        <div className="grid flex-1 grid-cols-2 gap-x-6 gap-y-3 sm:grid-cols-4 xl:gap-x-10">
                            <Figure
                                href="/projects"
                                label="Services"
                                value={running}
                                total={services.length}
                                note="running"
                            />
                            <Figure
                                href="/servers"
                                label="Servers"
                                value={online}
                                total={servers.length}
                                note="online"
                            />
                            <Figure
                                href="/projects"
                                label="Projects"
                                value={projects.length}
                                note={count(environmentCount, 'environment')}
                            />
                            <Figure
                                href="/deployments"
                                label="Deploys, 7 days"
                                value={week}
                                note={
                                    finished > 0
                                        ? `${Math.round((recent(activity.succeeded) / finished) * 100)}% succeeded · ${today} today`
                                        : `${today} today`
                                }
                            />
                        </div>
                    </div>
                </header>

                <div className="grid shrink-0 gap-4 lg:max-h-[54rem] lg:grow lg:grid-cols-[minmax(0,1fr)_17rem] 2xl:grid-cols-[minmax(0,1fr)_21rem]">
                    <div className="flex min-w-0 flex-col gap-4">
                        <section aria-label="Infrastructure" className="flex flex-col gap-2 lg:h-80 lg:shrink-0">
                            <Heading
                                title="Infrastructure"
                                control={selected && <ServerSwitcher servers={servers} selected={selected} />}
                            >
                                <span className="flex shrink-0 items-center gap-4 text-xs text-muted-foreground tabular-nums">
                                    {selected && selected.status !== 'offline' && selected.disk_percent !== null && (
                                        <span>
                                            Disk{' '}
                                            <span
                                                className={cn(
                                                    selected.disk_percent >= CRITICAL_PERCENT
                                                        ? 'text-danger'
                                                        : selected.disk_percent >= WARN_PERCENT
                                                          ? 'text-warning'
                                                          : 'text-foreground',
                                                )}
                                            >
                                                {Math.round(selected.disk_percent)}%
                                            </span>
                                        </span>
                                    )}
                                    <Link href={selected ? `/servers/${selected.id}` : '/servers'} className={LINK}>
                                        {selected ? (
                                            <>
                                                <span className="max-sm:hidden">Last hour · </span>open server →
                                            </>
                                        ) : (
                                            'All servers →'
                                        )}
                                    </Link>
                                </span>
                            </Heading>
                            {selected ? (
                                <Infrastructure key={selected.id} server={selected} history={history} />
                            ) : (
                                <Empty href="/servers" action="Add server">
                                    No servers in this workspace yet
                                </Empty>
                            )}
                        </section>

                        <section aria-label="Services" className="flex shrink-0 flex-col gap-2 lg:min-h-50 lg:flex-1">
                            <Heading title="Services" note={services.length || undefined}>
                                <span className="flex min-w-0 items-center gap-3">
                                    {projects.slice(0, LISTED_PROJECTS).map((project) => (
                                        <Link
                                            key={project.id}
                                            href={`/projects/${project.id}`}
                                            className={cn(LINK, 'hidden max-w-32 truncate sm:block')}
                                        >
                                            {project.name}
                                        </Link>
                                    ))}
                                    <Link href="/projects" className={cn(LINK, 'whitespace-nowrap')}>
                                        All projects →
                                    </Link>
                                </span>
                            </Heading>
                            {/* On desktop the rows are taken out of flow, so their count never sizes the column. */}
                            <div className="relative h-96 lg:h-auto lg:flex-1">
                                <div className="flex h-full flex-col lg:absolute lg:inset-0 lg:h-auto">
                                    {ranked.length === 0 ? (
                                        <Empty
                                            href="/projects"
                                            action={projects.length > 0 ? 'Open projects' : 'Create project'}
                                        >
                                            No services in this workspace yet
                                        </Empty>
                                    ) : (
                                        <ServiceTable services={ranked} names={names} />
                                    )}
                                </div>
                            </div>
                        </section>
                    </div>

                    <section aria-label="Activity" className="flex min-w-0 flex-col gap-2">
                        <Heading title="Activity">
                            <Link href="/deployments" className={LINK}>
                                All deployments →
                            </Link>
                        </Heading>
                        {deployments.length === 0 ? (
                            <Empty href="/projects" action="Open projects">
                                Nothing has been deployed yet
                            </Empty>
                        ) : (
                            <div className={cn(SURFACE, 'flex flex-1 flex-col overflow-hidden pb-1')}>
                                <ActivityChart activity={activity} />
                                <Timeline deployments={deployments} />
                            </div>
                        )}
                    </section>
                </div>
            </div>
        </>
    );
}
