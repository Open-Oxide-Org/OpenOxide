import { fullDate, lastChecked } from '../lib/deployment-format';
import { Head, router } from '@inertiajs/react';
import {
    Activity,
    Boxes,
    Cog,
    BrushCleaning,
    FolderOpen,
    LayoutDashboard,
    ListTree,
    MoreVertical,
    Package,
    RefreshCw,
    ScrollText,
    ShieldBan,
    ShieldCheck,
    Terminal,
    Trash2,
    Waypoints,
    Wrench,
} from 'lucide-react';
import { memo, useCallback, useEffect, useMemo, useRef, useState, useContext } from 'react';
import { ServerTerminalModal } from '../components/lazy';
import { ConfirmDialog, ToolbarButton } from '../components/ListKit';
import { OsLogo } from '../components/OsLogo';
import { ForceRemoveDialog } from '../components/servers/ForceRemoveDialog';
import { type MetricSample, percentOf } from '../components/servers/ServerMonitoring';
import { SetupSheet, type SetupRequest } from '../components/servers/SetupSheet';
import { type ServerApplication, StateDot } from '../components/servers/ServerSections';
import { AppsSection } from '../components/servers/show/AppsSection';
import { CleanupSection } from '../components/servers/show/CleanupSection';
import { DockerSection } from '../components/servers/show/docker/DockerSection';
import { DOCKER_VIEWS, type DockerView } from '../components/servers/show/docker/types';
import { Fail2BanSection } from '../components/servers/show/Fail2BanSection';
import { FileTreeSection } from '../components/servers/show/FileTreeSection';
import { FirewallSection } from '../components/servers/show/FirewallSection';
import { HostLogsSection } from '../components/servers/show/HostLogsSection';
import { type MonitoringRange, MonitoringSection, RangeSwitcher } from '../components/servers/show/MonitoringSection';
import { NetworkSection } from '../components/servers/show/NetworkSection';
import { OverviewSection } from '../components/servers/show/OverviewSection';
import { ProcessesSection } from '../components/servers/show/ProcessesSection';
import { SystemdSection } from '../components/servers/show/SystemdSection';
import { UpdatesSection } from '../components/servers/show/UpdatesSection';
import { useLiveContainers } from '../components/shared/liveContainers';
import { TestConnectionIcon } from '../components/shared/TestConnectionButton';
import { Button } from '../components/ui/button';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../components/ui/dropdown';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../components/ui/sheet';
import { useLiveServerMetrics } from '../hooks/useLiveServerMetrics';
import { PRIVATE_NETWORKS_ENABLED } from '../lib/features';
import { isAgentLost, shownStatus } from '../lib/servers';
import { setPageContext } from '../lib/pageContextNav';
import { echoEnabled } from '../lib/reverb';
import { cn } from '../lib/utils';
import type { AgentStatus } from '../types/agent';
import { DashboardRealtimeConnected } from '../hooks/useDashboardRealtime';

interface ServerRecord {
    id: number;
    name: string;
    host: string;
    port: number;
    username: string;
    is_local: boolean | null;
    status: 'pending' | 'online' | 'offline';
    os_info: string | null;
    docker_version: string | null;
    agent_version: string | null;
    agent_status: AgentStatus;
    transport: 'auto' | 'agent' | 'ssh';
    public_ip: string | null;
    proxy_status: 'not_installed' | 'running' | 'stopped' | 'error';
    swarm_state: string | null;
    swarm_role: 'manager' | 'worker' | null;
    last_checked_at: string | null;
    cpu_percent: number | null;
    memory_percent: number | null;
    mem_used: number | null;
    mem_total: number | null;
}

const SECTIONS = [
    { id: 'overview', label: 'Overview', icon: LayoutDashboard, description: null },
    { id: 'services', label: 'Services', icon: Package, description: 'Services deployed on this server.' },
    { id: 'docker', label: 'Docker', icon: Boxes, description: 'Docker resources on this server.' },
    {
        id: 'files',
        label: 'Files',
        icon: FolderOpen,
        description: 'Browse and edit files on this server.',
        admin: true,
    },
    { id: 'monitoring', label: 'Monitoring', icon: Activity, description: 'Resource usage and host metrics.' },
    // Command lines can carry secrets, so only those who administer the server see processes.
    {
        id: 'processes',
        label: 'Processes',
        icon: ListTree,
        description: 'Running processes on this server.',
        admin: true,
    },
    { id: 'systemd', label: 'Systemd', icon: Cog, description: 'Units and timers on this server.', admin: true },
    { id: 'logs', label: 'Logs', icon: ScrollText, description: 'Host journal of this server.', admin: true },
    { id: 'firewall', label: 'Firewall', icon: ShieldCheck, description: 'Firewall rules and listening ports.' },
    {
        id: 'network',
        label: 'Network',
        icon: Waypoints,
        description: 'Private network access.',
        admin: true,
    },
    { id: 'fail2ban', label: 'Fail2Ban', icon: ShieldBan, description: 'Banned addresses and jails.', admin: true },
    { id: 'updates', label: 'Packages', icon: Package, description: 'System packages.' },
] as const;

type SectionId = (typeof SECTIONS)[number]['id'];

const sectionsFor = (canAdminister: boolean) =>
    SECTIONS.filter(
        (section) => (canAdminister || !('admin' in section)) && (PRIVATE_NETWORKS_ENABLED || section.id !== 'network'),
    );

// Opened sections stay mounted while hidden, and live readings re-render the page every few seconds.
const Firewall = memo(FirewallSection);
const Fail2Ban = memo(Fail2BanSection);
const Network = memo(NetworkSection);
const Files = memo(FileTreeSection);
const Docker = memo(DockerSection);
const Updates = memo(UpdatesSection);

const CLEANUP_HASH = '#cleanup';

/** `#docker/images` names a section and its segment; `#containers` is the Docker tab's old address. */
function parseHash(hash: string): { section: string; view: DockerView | null } {
    if (hash === 'containers') return { section: 'docker', view: 'containers' };
    const [section, segment] = hash.split('/');
    return { section, view: DOCKER_VIEWS.find((view) => view === segment) ?? null };
}

const sectionHash = (section: string, view: DockerView) => (section === 'docker' ? `#docker/${view}` : `#${section}`);

const replaceHash = (hash: string) => window.history.replaceState(window.history.state, '', hash);

const SERVER_STATE = {
    online: 'running',
    offline: 'failed',
    pending: 'building',
} as const;
/** An hour of pushed samples. */
const PUSHED_POINTS = 720;
const SAMPLE_EVERY_MS = 5_000;
const RELOAD_MS = 5_000;
/** The server records one sample a minute. */
const HISTORY_EVERY_MS = 60_000;

function ServerShowPage({
    server: record,
    applications,
    history,
    historyAvailable,
    range,
    canAdminister,
}: {
    server: ServerRecord;
    applications: ServerApplication[];
    history: MetricSample[];
    historyAvailable: boolean;
    range: MonitoringRange | null;
    canAdminister: boolean;
}) {
    const server = useMemo(() => ({ ...record, status: shownStatus(record) }), [record]);
    const agentLost = isAgentLost(record);
    const sections = useMemo(() => sectionsFor(canAdminister), [canAdminister]);
    const isSection = useCallback(
        (value: string): value is SectionId => sections.some(({ id }) => id === value),
        [sections],
    );
    const [section, setSection] = useState<SectionId>(() => {
        const { section } = parseHash(window.location.hash.slice(1));
        return isSection(section) ? section : 'overview';
    });
    const [dockerView, setDockerView] = useState<DockerView>(
        () => parseHash(window.location.hash.slice(1)).view ?? 'containers',
    );
    const showingMetrics = section === 'monitoring';
    const [terminal, setTerminal] = useState(false);
    const [setup, setSetup] = useState<SetupRequest | null>(null);
    const [cleanup, setCleanup] = useState(() => window.location.hash === CLEANUP_HASH);
    const [confirmDelete, setConfirmDelete] = useState(false);
    const [confirmForce, setConfirmForce] = useState(false);
    const [testing, setTesting] = useState(false);
    // A section that owns its page action renders it into the header.
    const [headerSlot, setHeaderSlot] = useState<HTMLDivElement | null>(null);
    // A section that drills into one of its items replaces the title with where that is.
    const [titleSlot, setTitleSlot] = useState<HTMLDivElement | null>(null);
    const openSetup = (intent: SetupRequest['intent']) => setSetup({ server, intent, key: Date.now() });

    const { metricsFor, feeds: metricFeeds } = useLiveServerMetrics([server.id], { statusProp: 'server' });
    const { serverContainers, feeds: containerFeeds } = useLiveContainers([server.id]);
    const liveMetrics = metricsFor(server.id);
    const containers = serverContainers(server.id);

    const connected = useContext(DashboardRealtimeConnected);
    // Without a push channel the page asks for fresh figures instead.
    useEffect(() => {
        if (connected) return;
        const timer = window.setInterval(
            () => router.reload({ only: ['server', 'history', 'historyAvailable'] }),
            RELOAD_MS,
        );
        return () => window.clearInterval(timer);
    }, [connected]);

    const [pushed, setPushed] = useState<MetricSample[]>([]);
    const lastSampled = useRef(0);
    useEffect(() => {
        if (!liveMetrics || Date.now() - lastSampled.current < SAMPLE_EVERY_MS) return;
        lastSampled.current = Date.now();
        setPushed((previous) => [
            ...previous.slice(1 - PUSHED_POINTS),
            { ...liveMetrics, recorded_at: new Date().toISOString() },
        ]);
    }, [liveMetrics]);
    // Recorded history replaces the pushed readings, so the new minute takes the next one at once.
    useEffect(() => {
        lastSampled.current = 0;
    }, [history]);
    // Longer ranges are averaged server side, so live readings only extend the last hour.
    const samples = useMemo(() => {
        if (range !== null && range !== '1h') return history;
        const newest = history.length ? Date.parse(history[history.length - 1].recorded_at) : 0;
        return [...history, ...pushed.filter((sample) => Date.parse(sample.recorded_at) > newest)];
    }, [history, pushed, range]);

    const currentRange = range ?? '1h';
    const [loadingHistory, setLoadingHistory] = useState(false);

    // Pushed readings carry no traffic, so shown charts also fetch what the server has recorded since.
    const refresh = useRef<{ cancel: () => void } | null>(null);
    const charting = (section === 'overview' || showingMetrics) && echoEnabled && !loadingHistory;
    useEffect(() => {
        if (!charting) return;
        const timer = window.setInterval(() => {
            if (document.hidden) return;
            router.reload({
                only: ['history', 'historyAvailable', 'range'],
                onCancelToken: (token) => (refresh.current = token),
                onFinish: () => (refresh.current = null),
            });
        }, HISTORY_EVERY_MS);
        return () => window.clearInterval(timer);
    }, [charting]);

    const loadHistory = (next: MonitoringRange) => {
        // A late answer for the earlier range must not replace the new one.
        refresh.current?.cancel();
        router.get(
            `/servers/${server.id}?range=${next}#monitoring`,
            {},
            {
                only: ['server', 'history', 'historyAvailable', 'range'],
                preserveState: true,
                preserveScroll: true,
                replace: true,
                onStart: () => setLoadingHistory(true),
                onFinish: () => setLoadingHistory(false),
            },
        );
    };

    const cpu = liveMetrics?.cpu_percent ?? server.cpu_percent;
    const memUsed = liveMetrics?.mem_used ?? server.mem_used;
    const memTotal = liveMetrics?.mem_total ?? server.mem_total;
    const memory = memUsed != null && memTotal ? percentOf(memUsed, memTotal) : server.memory_percent;
    // Some transports push zeroes for the disk, so fall back to the last real reading.
    const diskReading = liveMetrics?.disk_total ? liveMetrics : samples.findLast((sample) => sample.disk_total > 0);
    const diskUsed = diskReading?.disk_used ?? null;
    const diskTotal = diskReading?.disk_total ?? null;
    const disk = diskUsed != null && diskTotal ? percentOf(diskUsed, diskTotal) : null;
    const running = containers?.filter((c) => c.state === 'running').length ?? liveMetrics?.containers_running ?? null;

    const address = server.is_local ? 'This machine' : `${server.username}@${server.host}:${server.port}`;

    // The breadcrumb already names the server, so only the overview repeats it.
    const { label, description } = SECTIONS.find(({ id }) => id === section) ?? SECTIONS[0];
    const title = section === 'overview' ? server.name : label;

    const selectSection = useCallback(
        (target: string) => {
            const { section: id, view } = parseHash(target);
            if (!isSection(id)) return;
            setSection(id);
            if (view) setDockerView(view);
            replaceHash(sectionHash(id, view ?? dockerView));
        },
        [isSection, dockerView],
    );

    const selectDockerView = useCallback((view: DockerView) => {
        setDockerView(view);
        replaceHash(sectionHash('docker', view));
    }, []);

    const toggleCleanup = useCallback(
        (open: boolean) => {
            setCleanup(open);
            replaceHash(open ? CLEANUP_HASH : sectionHash(section, dockerView));
        },
        [section, dockerView],
    );
    const openCleanup = useCallback(() => toggleCleanup(true), [toggleCleanup]);

    useEffect(() => {
        setPageContext({
            backLabel: 'Servers',
            backHref: '/servers',
            items: sections.map(({ id, label, icon }) => ({ id, label, icon })),
            active: section,
            breadcrumbs: [{ label: 'Servers', href: '/servers' }, { label: server.name }],
            onSelect: selectSection,
        });
    }, [section, sections, server.name, selectSection]);
    useEffect(() => () => setPageContext(null), []);

    const testConnection = () =>
        router.post(
            `/servers/${server.id}/test`,
            {},
            {
                preserveScroll: true,
                onStart: () => setTesting(true),
                onFinish: () => setTesting(false),
            },
        );

    return (
        <>
            <Head title={server.name} />
            {metricFeeds}
            {containerFeeds}
            <div
                data-slot="page-inset"
                className={cn(
                    'mx-auto flex h-full w-full max-w-[1920px] min-w-0 flex-col gap-5',
                    // The charts grow the page and scroll with it; other sections scroll inside themselves.
                    showingMetrics ? 'min-h-fit' : 'min-h-0',
                )}
            >
                <header
                    className={cn(
                        'flex shrink-0 items-center justify-between gap-4',
                        section === 'files' && 'max-lg:flex-wrap max-lg:gap-y-3 lg:[&>:first-child]:shrink-0',
                    )}
                >
                    <div className="flex min-w-0 items-center gap-3.5">
                        {section === 'overview' && (
                            <div className="shrink-0 [&>div]:size-9 [&>div]:rounded-none [&>div]:border-0 [&>div]:bg-transparent [&>div>*]:size-9">
                                <OsLogo osInfo={server.os_info} />
                            </div>
                        )}
                        <div ref={setTitleSlot} className="peer min-w-0 empty:hidden" />
                        <div className="min-w-0 peer-[:not(:empty)]:hidden">
                            <h2 className="truncate text-xl/7 font-semibold tracking-[-0.02em] text-foreground">
                                {title}
                            </h2>
                            {description ? (
                                <p className="truncate text-xs text-muted-foreground">{description}</p>
                            ) : (
                                <p className="flex min-w-0 items-center gap-2 text-xs text-muted-foreground">
                                    <StateDot state={SERVER_STATE[server.status]} label={server.status} />
                                    <span aria-hidden="true">·</span>
                                    <span className="truncate">{address}</span>
                                    {agentLost && (
                                        <>
                                            <span aria-hidden="true">·</span>
                                            <span className="shrink-0 text-danger">agent {record.agent_status}</span>
                                        </>
                                    )}
                                    {server.last_checked_at && server.agent_status !== 'connected' && (
                                        <>
                                            <span aria-hidden="true">·</span>
                                            <span className="shrink-0" title={fullDate(server.last_checked_at)}>
                                                {lastChecked(server.last_checked_at)}
                                            </span>
                                        </>
                                    )}
                                </p>
                            )}
                        </div>
                    </div>
                    {(section === 'firewall' ||
                        section === 'network' ||
                        section === 'fail2ban' ||
                        section === 'updates' ||
                        section === 'processes' ||
                        section === 'systemd' ||
                        section === 'files' ||
                        (section === 'docker' && canAdminister)) && (
                        <div
                            ref={setHeaderSlot}
                            className={cn(
                                'flex items-center',
                                section === 'files'
                                    ? 'min-w-0 gap-3 empty:hidden max-lg:w-full sm:gap-6'
                                    : 'shrink-0 gap-2',
                            )}
                        />
                    )}
                    {showingMetrics && (
                        <div className="flex shrink-0 items-center gap-2">
                            <RangeSwitcher
                                range={currentRange}
                                onChange={loadHistory}
                                className="h-8 items-center bg-card max-sm:[&_button]:px-2"
                            />
                            <ToolbarButton
                                icon={RefreshCw}
                                aria-label="Refresh"
                                title="Refresh"
                                disabled={loadingHistory}
                                onClick={() => loadHistory(currentRange)}
                                className={cn('px-2.5', loadingHistory && '[&_svg]:animate-spin')}
                            />
                        </div>
                    )}
                    {section === 'overview' && (
                        <div className="flex shrink-0 items-center gap-2">
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                className="size-8"
                                aria-label="Test connection"
                                title="Test connection"
                                aria-busy={testing}
                                onClick={testConnection}
                                disabled={testing}
                            >
                                <TestConnectionIcon testing={testing} className="size-4" />
                            </Button>
                            {canAdminister && (
                                <Button
                                    type="button"
                                    variant="outline"
                                    size="icon"
                                    className="size-8"
                                    aria-label="Terminal"
                                    title="Terminal"
                                    onClick={() => setTerminal(true)}
                                >
                                    <Terminal />
                                </Button>
                            )}
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                className="size-8"
                                aria-label="Docker Cleanup"
                                title="Docker Cleanup"
                                onClick={() => toggleCleanup(true)}
                            >
                                <BrushCleaning />
                            </Button>
                            {!server.is_local && (
                                <DropdownMenu>
                                    <DropdownMenuTrigger
                                        render={
                                            <Button
                                                type="button"
                                                variant="outline"
                                                size="icon"
                                                className="size-8"
                                                aria-label="More actions"
                                                title="More actions"
                                            >
                                                <MoreVertical />
                                            </Button>
                                        }
                                    />
                                    <DropdownMenuContent align="end" className="w-44">
                                        <DropdownMenuItem className="gap-2 text-xs" onClick={() => openSetup('ask')}>
                                            <Wrench className="size-3.5" /> Setup server
                                        </DropdownMenuItem>
                                        <DropdownMenuItem className="gap-2 text-xs" onClick={() => openSetup('logs')}>
                                            <ScrollText className="size-3.5" /> Setup logs
                                        </DropdownMenuItem>
                                        <DropdownMenuSeparator />
                                        <DropdownMenuItem
                                            variant="destructive"
                                            className="gap-2 text-xs"
                                            onClick={() =>
                                                record.status === 'offline' || applications.length > 0
                                                    ? setConfirmForce(true)
                                                    : setConfirmDelete(true)
                                            }
                                        >
                                            <Trash2 className="size-3.5" /> Delete
                                        </DropdownMenuItem>
                                    </DropdownMenuContent>
                                </DropdownMenu>
                            )}
                        </div>
                    )}
                </header>

                {section === 'overview' && (
                    <OverviewSection
                        server={server}
                        applications={applications}
                        containers={containers}
                        runningContainers={running}
                        samples={samples}
                        range={currentRange}
                        cpu={cpu}
                        memory={memory}
                        memUsed={memUsed}
                        memTotal={memTotal}
                        disk={disk}
                        diskUsed={diskUsed}
                        diskTotal={diskTotal}
                        onSelectSection={selectSection}
                    />
                )}
                {section === 'services' && <AppsSection applications={applications} />}
                {section === 'processes' && <ProcessesSection serverId={server.id} headerSlot={headerSlot} />}
                {section === 'systemd' && <SystemdSection serverId={server.id} headerSlot={headerSlot} />}
                {section === 'logs' && <HostLogsSection serverId={server.id} />}
                {showingMetrics && (
                    <MonitoringSection
                        samples={samples}
                        cpu={cpu}
                        memUsed={memUsed}
                        memTotal={memTotal}
                        diskUsed={diskUsed}
                        diskTotal={diskTotal}
                        range={currentRange}
                        loading={loadingHistory}
                        available={historyAvailable}
                    />
                )}
                {/* Mounted once opened so the SSH lookups run only when someone asks for them. */}
                <Lazy active={section === 'docker'}>
                    <Docker
                        server={server}
                        active={section === 'docker'}
                        canAdminister={canAdminister}
                        view={dockerView}
                        onViewChange={selectDockerView}
                        headerSlot={section === 'docker' ? headerSlot : null}
                        titleSlot={section === 'docker' ? titleSlot : null}
                        onCleanup={openCleanup}
                        containers={containers}
                        applications={applications}
                    />
                </Lazy>
                <Lazy active={section === 'firewall'}>
                    <Firewall
                        serverId={server.id}
                        serverName={server.name}
                        canAdminister={canAdminister}
                        headerSlot={section === 'firewall' ? headerSlot : null}
                        onSelectSection={selectSection}
                        active={section === 'firewall'}
                    />
                </Lazy>
                <Lazy active={section === 'network'}>
                    <Network
                        active={section === 'network'}
                        serverId={server.id}
                        serverName={server.name}
                        inCluster={server.swarm_state === 'active'}
                        headerSlot={section === 'network' ? headerSlot : null}
                    />
                </Lazy>
                <Lazy active={section === 'fail2ban'}>
                    <Fail2Ban
                        active={section === 'fail2ban'}
                        serverId={server.id}
                        serverName={server.name}
                        canAdminister={canAdminister}
                        headerSlot={section === 'fail2ban' ? headerSlot : null}
                    />
                </Lazy>
                <Lazy active={section === 'files'}>
                    <Files
                        serverId={server.id}
                        canAdminister={canAdminister}
                        active={section === 'files'}
                        headerSlot={section === 'files' ? headerSlot : null}
                    />
                </Lazy>
                <Lazy active={section === 'updates'}>
                    <Updates
                        server={server}
                        canAdminister={canAdminister}
                        headerSlot={section === 'updates' ? headerSlot : null}
                        active={section === 'updates'}
                    />
                </Lazy>
            </div>

            <Sheet open={cleanup} onOpenChange={toggleCleanup}>
                <SheetContent
                    side="right"
                    className="overflow-hidden p-0 data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-[min(920px,calc(100vw-1.5rem))]"
                >
                    <SheetHeader>
                        <SheetTitle>Docker Cleanup</SheetTitle>
                        <SheetDescription>Reclaim unused Docker disk space.</SheetDescription>
                    </SheetHeader>
                    <div className="flex min-h-0 flex-1 flex-col px-6 py-5">
                        <CleanupSection serverId={server.id} active={cleanup} canAdminister={canAdminister} />
                    </div>
                </SheetContent>
            </Sheet>
            <SetupSheet request={setup} onClose={() => setSetup(null)} />
            <ServerTerminalModal server={terminal ? server : null} onClose={() => setTerminal(false)} />
            <ConfirmDialog
                open={confirmDelete}
                onClose={() => setConfirmDelete(false)}
                onConfirm={() => router.delete(`/servers/${server.id}`)}
                title="Delete Server"
                description={`Are you sure you want to delete "${server.name}" (${server.host})?`}
            />
            <ForceRemoveDialog
                server={confirmForce ? { ...record, service_count: applications.length } : null}
                onClose={() => setConfirmForce(false)}
            />
        </>
    );
}

function Lazy({ active, children }: { active: boolean; children: React.ReactNode }) {
    const [opened, setOpened] = useState(active);
    if (active && !opened) setOpened(true);

    return opened ? (
        <div hidden={!active} className="flex min-h-0 flex-1 flex-col">
            {children}
        </div>
    ) : null;
}

export default function ServerShow(props: Parameters<typeof ServerShowPage>[0]) {
    return <ServerShowPage key={props.server.id} {...props} />;
}
