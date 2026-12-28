import { RowMenu } from '../components/ListKit';
import { useActiveWorkspaceKey } from '../hooks/useActiveWorkspaceKey';
import { Head, Link, router, useForm, useHttp, usePage } from '@inertiajs/react';
import { connectionTestFeedback } from '../lib/connectionTest';
import { TestConnectionButton, TestConnectionIcon } from '../components/shared/TestConnectionButton';
import { memoryPercent, useLiveServerMetrics } from '../hooks/useLiveServerMetrics';
import { ForceRemoveDialog } from '../components/servers/ForceRemoveDialog';
import { useRetained } from '../hooks/useRetained';
import { CellTitle, DataTable, PaginationFooter, Td, Th, Tr, usePagination } from '../components/ui/table';
import {
    Activity,
    Bot,
    CheckCircle2,
    Loader2,
    Network,
    Pencil,
    Plus,
    ScrollText,
    Server,
    Terminal,
    Trash2,
    Wrench,
    XCircle,
    Zap,
} from 'lucide-react';
import { type FormEvent, useEffect, useMemo, useState } from 'react';
import { SetupSheet, type SetupRequest } from '../components/servers/SetupSheet';
import { isSettingUp, type SetupSummary } from '../lib/serverSetup';
import { OsLogo } from '../components/OsLogo';
import { dockerLabel, ServerCard } from '../components/servers/ServerCard';
import { useHoverPrefetch } from '../lib/pagePrefetch';
import { serverRoute, type ServerRoute, shortOsName, shownStatus } from '../lib/servers';
import { formatMemoryPair } from '../components/shared/serviceStats';
import { SshKeySteps } from '../components/servers/SshKeyInstall';
import { ServerTerminalModal } from '../components/lazy';
import { lastChecked } from '../lib/deployment-format';
import type { AgentStatus } from '../types/agent';
import { csrfToken } from '../lib/csrfToken';
import {
    ConfirmDialog,
    ListRegion,
    SectionHeader,
    Toolbar,
    ToolbarSearch,
    ViewGrid,
    ViewToggle,
    useViewMode,
    FilterMenu,
    ClearFilters,
} from '../components/ListKit';
import { Button } from '../components/ui/button';
import { DotLabel, type DotTone } from '../components/ui/dot-label';
import { SearchSelect } from '../components/ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../components/ui/sheet';
import { DropdownMenuItem } from '../components/ui/dropdown';
import { SshKeyIcon, sshKeyOption } from '../components/shared/ResourceIcons';
import { allOption, dotOption, iconOption } from '../components/shared/OptionIcons';

const SERVER_STATUS = {
    online: { tone: 'success', label: 'Online' },
    offline: { tone: 'danger', label: 'Offline' },
    pending: { tone: 'warning', label: 'Pending' },
} as const;

const ROUTE = {
    agent: { tone: 'success', label: 'Connected' },
    updating: { tone: 'info', label: 'Updating' },
    fallback: { tone: 'warning', label: 'SSH fallback' },
    disconnected: { tone: 'danger', label: 'Disconnected' },
    ssh: { tone: 'muted', label: 'SSH only' },
} as const satisfies Record<ServerRoute, { tone: DotTone; label: string }>;

function Usage({ percent, title }: { percent: number | null; title?: string }) {
    if (percent === null) return <span className="text-muted-foreground">—</span>;

    const [bar, text] =
        percent >= 90
            ? ['bg-danger-solid', 'text-danger']
            : percent >= 75
              ? ['bg-warning-solid', 'text-warning']
              : ['bg-foreground/50', 'text-foreground/90'];

    return (
        <div title={title} className="flex w-full items-center gap-2.5">
            <div aria-hidden className="h-1 min-w-0 flex-1 overflow-hidden rounded-full bg-foreground/10">
                <div
                    className={`h-full rounded-full ${bar}`}
                    style={{ width: `${Math.min(100, Math.max(0, percent))}%` }}
                />
            </div>
            <span className={`w-9 shrink-0 text-right text-xs ${text}`}>{Math.round(percent)}%</span>
        </div>
    );
}

interface SshKey {
    id: number;
    name: string;
    public_key: string;
}

interface Server {
    id: number;
    name: string;
    host: string;
    port: number;
    username: string;
    is_local: boolean | null;
    ssh_key_id?: number | null;
    status: 'pending' | 'online' | 'offline';
    os_info?: string | null;
    docker_version?: string | null;
    agent_version?: string | null;
    agent_status?: AgentStatus;
    last_checked_at?: string | null;
    transport?: 'auto' | 'agent' | 'ssh';
    swarm_role?: 'manager' | 'worker' | null;
    swarm_state?: string | null;
    latest_setup?: SetupSummary;
    cpu_percent: number | null;
    memory_percent: number | null;
    mem_used?: number | null;
    mem_total?: number | null;
    created_at?: string;
    updated_at?: string;
}

function ServersPage({ servers: listed, sshKeys }: { servers: Server[]; sshKeys: SshKey[] }) {
    const { metrics: liveMetrics, feeds: metricFeeds } = useLiveServerMetrics(
        listed.map((server) => server.id),
        { reload: true, statusProp: 'servers' },
    );
    // Pushed figures replace the page's as they arrive, so cards, rows and the sheet move together.
    const servers = useMemo(
        () =>
            listed.map((row) => {
                const server = { ...row, status: shownStatus(row), route: serverRoute(row) };
                const live = liveMetrics[row.id];
                return live
                    ? {
                          ...server,
                          cpu_percent: live.cpu_percent,
                          memory_percent: memoryPercent(live),
                          mem_used: live.mem_used,
                          mem_total: live.mem_total,
                      }
                    : server;
            }),
        [listed, liveMetrics],
    );

    const [search, setSearch] = useState('');
    const [statusFilter, setStatusFilter] = useState('all');
    const [transportFilter, setTransportFilter] = useState('all');
    const [view, setView] = useViewMode('servers', 'grid');
    const [sheetOpen, setSheetOpen] = useState(false);
    const [editing, setEditing] = useState<Server | null>(null);
    const [deleteTarget, setDeleteTarget] = useState<Server | null>(null);
    const [terminalServer, setTerminalServer] = useState<Server | null>(null);
    const [setup, setSetup] = useState<SetupRequest | null>(null);
    const [knownIds, setKnownIds] = useState<number[] | null>(null);
    const [onboardId, setOnboardId] = useState<number | null>(null);
    const [sshReady, setSshReady] = useState(false);
    const onboarding = servers.find((s) => s.id === onboardId);
    const onboardKey = sshKeys.find((k) => k.id === onboarding?.ssh_key_id);
    const [contextMenu, setContextMenu] = useState<{
        x: number;
        y: number;
        server: Server;
    } | null>(null);
    const shownMenu = useRetained(contextMenu);
    const [testResult, setTestResult] = useState<{
        ok: boolean;
        message: string;
    } | null>(null);
    const testHttp = useHttp();

    const [forceTarget, setForceTarget] = useState<Server | null>(null);
    const requestDelete = (server: Server) =>
        // A lost agent alone is no reason to skip the cleanup over SSH.
        listed.find(({ id }) => id === server.id)?.status === 'offline'
            ? setForceTarget(server)
            : setDeleteTarget(server);

    // A refused delete offers to force it, whether it was asked for here or on the server page.
    const { blockedServer } = usePage<{ blockedServer: number | null }>().props;
    const offerForce = (id: number | null) => setForceTarget(listed.find((server) => server.id === id) ?? null);
    useEffect(() => {
        if (blockedServer) offerForce(blockedServer);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const openSetup = (server: Server, intent: SetupRequest['intent']) => setSetup({ server, intent, key: Date.now() });
    // A run in progress is only followed; otherwise the sheet asks before starting one.
    const askSetup = (server: Server) => openSetup(server, isSettingUp(server.latest_setup) ? 'logs' : 'ask');

    // Cards of running setups catch up even with the sheet closed.
    const settingUp = listed.some((server) => isSettingUp(server.latest_setup));
    useEffect(() => {
        if (!settingUp) return;
        const timer = window.setInterval(() => router.reload({ only: ['servers'] }), 5000);
        return () => window.clearInterval(timer);
    }, [settingUp]);

    // The server page links here to re-run the setup of one server.
    useEffect(() => {
        const params = new URLSearchParams(window.location.search);
        const id = Number(params.get('setup'));
        if (!id) return;
        const target = listed.find((server) => server.id === id);
        if (target) askSetup(target);
        window.history.replaceState(window.history.state, '', '/servers');
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const { data, setData, post, patch, processing, reset, errors } = useForm({
        name: '',
        host: '',
        port: 22,
        username: 'root',
        ssh_key_id: sshKeys[0]?.id ?? 0,
        bootstrap_password: '',
    });

    useEffect(() => {
        if (!contextMenu) return;
        const close = () => setContextMenu(null);
        window.addEventListener('click', close);
        window.addEventListener('contextmenu', close);
        return () => {
            window.removeEventListener('click', close);
            window.removeEventListener('contextmenu', close);
        };
    }, [contextMenu]);

    const openCreate = () => {
        setEditing(null);
        setData({
            name: '',
            host: '',
            port: 22,
            username: 'root',
            ssh_key_id: sshKeys[0]?.id ?? 0,
            bootstrap_password: '',
        });
        setTestResult(null);
        setOnboardId(null);
        setSheetOpen(true);
    };

    const openEdit = (server: Server) => {
        setEditing(server);
        setData({
            name: server.name,
            host: server.host,
            port: server.port,
            username: server.username,
            ssh_key_id: server.ssh_key_id ?? sshKeys[0]?.id ?? 0,
            bootstrap_password: '',
        });
        setTestResult(null);
        setOnboardId(null);
        setSheetOpen(true);
    };

    const openDetail = (server: Server) => router.visit(`/servers/${server.id}`);
    const hoverPrefetch = useHoverPrefetch();

    const filtered = useMemo(() => {
        const q = search.trim().toLowerCase();
        return servers.filter(
            (s) =>
                (statusFilter === 'all' || s.status === statusFilter) &&
                (transportFilter === 'all' || (s.transport ?? 'auto') === transportFilter) &&
                (s.name.toLowerCase().includes(q) || s.host.toLowerCase().includes(q)),
        );
    }, [servers, search, statusFilter, transportFilter]);

    const pagination = usePagination(filtered, 'servers');

    const submit = (e: FormEvent) => {
        e.preventDefault();
        if (editing) {
            patch(`/servers/${editing.id}`, {
                onSuccess: () => {
                    setSheetOpen(false);
                },
            });
            return;
        }
        setKnownIds(servers.map((s) => s.id));
        post('/servers', {
            onError: () => setKnownIds(null),
        });
    };

    // The created server arrives with the refreshed props; continue into SSH onboarding.
    useEffect(() => {
        if (!knownIds) return;
        const created = servers.find((s) => !knownIds.includes(s.id));
        if (!created) return;
        setKnownIds(null);
        setOnboardId(created.id);
        setSshReady(created.status === 'online');
    }, [knownIds, servers]);

    // Poll until the user has pasted the public key on the VPS.
    useEffect(() => {
        if (!sheetOpen || !onboarding || sshReady || !onboarding.ssh_key_id) return;
        let stopped = false;
        const attempt = async () => {
            try {
                const res = await fetch('/servers/test', {
                    method: 'POST',
                    headers: {
                        Accept: 'application/json',
                        'Content-Type': 'application/json',
                        'X-XSRF-TOKEN': csrfToken(),
                    },
                    body: JSON.stringify({
                        host: onboarding.host,
                        port: onboarding.port,
                        username: onboarding.username,
                        ssh_key_id: onboarding.ssh_key_id,
                    }),
                });
                const result = (await res.json()) as { ok?: boolean };
                if (!stopped && result.ok) {
                    setSshReady(true);
                    router.post(`/servers/${onboarding.id}/test`, {}, { preserveScroll: true, preserveState: true });
                }
            } catch {
                // keep polling
            }
        };
        void attempt();
        const timer = window.setInterval(() => void attempt(), 4000);
        return () => {
            stopped = true;
            window.clearInterval(timer);
        };
    }, [sheetOpen, onboarding?.id, sshReady]); // eslint-disable-line react-hooks/exhaustive-deps

    const testFormConnection = () => {
        setTestResult(null);
        testHttp.setData({
            host: data.host,
            port: data.port,
            username: data.username,
            ssh_key_id: data.ssh_key_id,
        });
        void testHttp.post(
            '/servers/test',
            connectionTestFeedback({
                successMessage: 'SSH connection succeeded.',
                failureMessage: 'SSH connection failed.',
                strictSuccess: true,
                onResult: setTestResult,
            }),
        );
    };

    const testConnection = (id: number) => {
        router.post(`/servers/${id}/test`);
    };

    const confirmDelete = () => {
        if (!deleteTarget) return;
        router.delete(`/servers/${deleteTarget.id}`, {
            onSuccess: (page) => {
                const blocked = page.props.blockedServer;
                if (typeof blocked === 'number') offerForce(blocked);
            },
            onFinish: () => setDeleteTarget(null),
        });
    };

    return (
        <>
            {metricFeeds}
            <Head title="Servers" />
            <SectionHeader
                title="Servers"
                description="Bare-metal and VPS hosts OpenOxide provisions and deploys your services onto over SSH."
                action={
                    <button
                        type="button"
                        onClick={() => openCreate()}
                        className="flex h-9 items-center gap-1.5 rounded-md bg-primary px-3 text-xs font-medium text-primary-foreground transition-opacity hover:opacity-90"
                    >
                        <Plus className="size-3.5" />
                        New Server
                    </button>
                }
            />

            <Toolbar action={<ViewToggle view={view} onChange={setView} />}>
                <ToolbarSearch value={search} onChange={setSearch} placeholder="Search servers by name or host..." />
                <FilterMenu
                    title="Status"
                    value={statusFilter}
                    onChange={setStatusFilter}
                    options={[
                        allOption('all', 'All statuses', Activity),
                        dotOption('online', 'Online', 'success'),
                        dotOption('offline', 'Offline', 'danger'),
                        dotOption('pending', 'Pending', 'warning', true),
                    ]}
                />
                <FilterMenu
                    title="Transport"
                    value={transportFilter}
                    onChange={setTransportFilter}
                    options={[
                        allOption('all', 'All transports', Network),
                        iconOption('auto', 'Auto', Zap),
                        iconOption('agent', 'Agent', Bot),
                        iconOption('ssh', 'SSH', Terminal),
                    ]}
                />
                {(search || statusFilter !== 'all' || transportFilter !== 'all') && (
                    <ClearFilters
                        onClick={() => {
                            setSearch('');
                            setStatusFilter('all');
                            setTransportFilter('all');
                        }}
                    />
                )}
            </Toolbar>

            <ListRegion>
                {filtered.length === 0 ? (
                    <div className="rounded-xl border border-dashed border-border p-12 text-center text-sm text-muted-foreground">
                        {servers.length === 0
                            ? 'No servers yet. Click "New Server" to connect your first host over SSH.'
                            : 'No servers match your filters.'}
                    </div>
                ) : view === 'grid' ? (
                    <ViewGrid>
                        {filtered.map((server) => (
                            <ServerCard
                                key={server.id}
                                server={server}
                                settingUp={isSettingUp(server.latest_setup)}
                                {...hoverPrefetch(`/servers/${server.id}`)}
                                onOpen={() => openDetail(server)}
                                onContextMenu={(e) => {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    setContextMenu({
                                        x: Math.min(e.clientX, window.innerWidth - 190),
                                        y: Math.min(e.clientY, window.innerHeight - 260),
                                        server,
                                    });
                                }}
                            />
                        ))}
                    </ViewGrid>
                ) : (
                    <DataTable
                        storageKey="servers-columns-v2"
                        minWidth={330}
                        head={
                            <>
                                <Th first>Server</Th>
                                <Th width={100}>Status</Th>
                                <Th width={128} className="max-md:hidden">
                                    Agent
                                </Th>
                                <Th width={128} className="max-xl:hidden">
                                    OS
                                </Th>
                                <Th width={96} className="max-xl:hidden">
                                    Docker
                                </Th>
                                <Th align="right" width={108} className="max-lg:hidden">
                                    CPU
                                </Th>
                                <Th align="right" width={108} className="max-lg:hidden">
                                    Memory
                                </Th>
                                <Th align="right" width={64}>
                                    Actions
                                </Th>
                            </>
                        }
                        footer={<PaginationFooter pagination={pagination} noun="server" />}
                    >
                        {pagination.paged.map((server) => (
                            <Tr
                                key={server.id}
                                {...hoverPrefetch(`/servers/${server.id}`)}
                                onClick={() => openDetail(server)}
                                onContextMenu={(e) => {
                                    e.preventDefault();
                                    e.stopPropagation();
                                    setContextMenu({
                                        x: Math.min(e.clientX, window.innerWidth - 190),
                                        y: Math.min(e.clientY, window.innerHeight - 260),
                                        server,
                                    });
                                }}
                            >
                                <Td first>
                                    <CellTitle
                                        icon={<OsLogo osInfo={server.os_info} />}
                                        title={<span title={server.name}>{server.name}</span>}
                                        subtitle={
                                            <span title={`${server.username}@${server.host}:${server.port}`}>
                                                {server.is_local ? 'This machine' : server.host}
                                            </span>
                                        }
                                        mono
                                    />
                                </Td>
                                <Td>
                                    <DotLabel
                                        tone={SERVER_STATUS[server.status].tone}
                                        // A connected agent reports by heartbeat, so its last SSH probe is old news.
                                        title={
                                            server.route !== 'agent' && server.last_checked_at
                                                ? `SSH ${lastChecked(server.last_checked_at)}`
                                                : undefined
                                        }
                                    >
                                        {SERVER_STATUS[server.status].label}
                                    </DotLabel>
                                </Td>
                                <Td className="max-md:hidden">
                                    <DotLabel
                                        tone={ROUTE[server.route].tone}
                                        pulse={server.route === 'updating'}
                                        title={
                                            server.agent_version
                                                ? `Agent ${server.agent_version} · ${server.agent_status ?? 'disconnected'}`
                                                : 'No agent installed'
                                        }
                                    >
                                        {ROUTE[server.route].label}
                                    </DotLabel>
                                </Td>
                                <Td className="max-xl:hidden">
                                    {server.os_info ? (
                                        <span className="truncate" title={server.os_info}>
                                            {shortOsName(server.os_info)}
                                        </span>
                                    ) : (
                                        <span className="text-muted-foreground">—</span>
                                    )}
                                </Td>
                                <Td mono muted className="max-xl:hidden">
                                    <span className="truncate" title={server.docker_version ?? undefined}>
                                        {dockerLabel(server.docker_version)?.replace('Docker ', '') || '—'}
                                    </span>
                                </Td>
                                <Td align="right" className="max-lg:hidden">
                                    <Usage percent={server.cpu_percent} />
                                </Td>
                                <Td align="right" className="max-lg:hidden">
                                    <Usage
                                        percent={server.memory_percent}
                                        title={
                                            server.mem_used != null && server.mem_total
                                                ? formatMemoryPair(server.mem_used, server.mem_total)
                                                : undefined
                                        }
                                    />
                                </Td>
                                <Td align="right">
                                    <RowMenu
                                        label={server.name}
                                        onEdit={server.is_local ? undefined : () => openEdit(server)}
                                        onDelete={server.is_local ? undefined : () => requestDelete(server)}
                                    >
                                        <DropdownMenuItem onClick={() => askSetup(server)} className="gap-2 text-xs">
                                            <Wrench className="size-3.5" /> Setup server
                                        </DropdownMenuItem>
                                        {server.latest_setup && (
                                            <DropdownMenuItem
                                                onClick={() => openSetup(server, 'logs')}
                                                className="gap-2 text-xs"
                                            >
                                                <ScrollText className="size-3.5" /> Setup logs
                                            </DropdownMenuItem>
                                        )}
                                        <DropdownMenuItem
                                            onClick={() => setTerminalServer(server)}
                                            className="gap-2 text-xs"
                                        >
                                            <Terminal className="size-3.5" /> Terminal
                                        </DropdownMenuItem>
                                        <DropdownMenuItem
                                            onClick={() => testConnection(server.id)}
                                            className="gap-2 text-xs"
                                        >
                                            <TestConnectionIcon testing={false} /> Test connection
                                        </DropdownMenuItem>
                                    </RowMenu>
                                </Td>
                            </Tr>
                        ))}
                    </DataTable>
                )}
            </ListRegion>

            <Sheet
                open={sheetOpen}
                onOpenChange={setSheetOpen}
                onOpenChangeComplete={(open) => {
                    if (!open) {
                        reset('name', 'host', 'bootstrap_password');
                        setEditing(null);
                        setTestResult(null);
                        setOnboardId(null);
                    }
                }}
            >
                <SheetContent side="right">
                    <SheetHeader>
                        <SheetTitle>
                            {editing
                                ? `Edit ${editing.name}`
                                : onboarding
                                  ? `Connect ${onboarding.name}`
                                  : 'New Server'}
                        </SheetTitle>
                        <SheetDescription>Connect any VPS or bare-metal node directly over SSH.</SheetDescription>
                    </SheetHeader>

                    {onboarding ? (
                        <>
                            <div className="flex flex-1 flex-col gap-4 overflow-y-auto px-6 py-6">
                                <div className="text-xs text-muted-foreground">
                                    <span className="font-mono text-foreground">
                                        {onboarding.username}@{onboarding.host}:{onboarding.port}
                                    </span>{' '}
                                    was added.
                                </div>
                                {sshReady ? (
                                    <div className="flex items-start gap-2 rounded-lg border border-success-border bg-success-bg px-3 py-2.5 text-xs text-success">
                                        <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" />
                                        <span>SSH connected. Run Setup Server to install Docker, Swarm and tools?</span>
                                    </div>
                                ) : (
                                    <>
                                        {onboardKey ? (
                                            <SshKeySteps
                                                username={onboarding.username}
                                                host={onboarding.host}
                                                port={onboarding.port}
                                                keyName={onboardKey.name}
                                                publicKey={onboardKey.public_key}
                                            />
                                        ) : (
                                            <p className="text-xs text-danger">SSH key not found.</p>
                                        )}
                                        <div className="flex items-center gap-2 rounded-lg border border-border bg-secondary/40 px-3 py-2.5 text-xs text-muted-foreground">
                                            <Loader2 className="size-3.5 shrink-0 animate-spin" />
                                            Waiting for SSH to connect… this updates automatically.
                                        </div>
                                    </>
                                )}
                            </div>
                            <SheetFooter className="justify-between">
                                <Button type="button" variant="ghost" onClick={() => setSheetOpen(false)}>
                                    {sshReady ? 'Skip for now' : 'Close'}
                                </Button>
                                {sshReady && (
                                    <Button
                                        type="button"
                                        className="h-10 px-5"
                                        onClick={() => {
                                            setSheetOpen(false);
                                            openSetup(onboarding, 'run');
                                        }}
                                    >
                                        <Wrench className="size-3.5" /> Setup Server
                                    </Button>
                                )}
                            </SheetFooter>
                        </>
                    ) : sshKeys.length === 0 && !editing?.is_local ? (
                        <div className="p-6">
                            <div className="rounded-lg border border-border bg-secondary/40 p-4 text-xs text-muted-foreground">
                                Create an{' '}
                                <Link href="/ssh-keys" className="font-medium text-foreground underline">
                                    SSH Key
                                </Link>{' '}
                                first before adding a server.
                            </div>
                        </div>
                    ) : (
                        <>
                            <form
                                id="server-create-form"
                                onSubmit={submit}
                                className="flex flex-1 flex-col gap-4 overflow-y-auto px-6 py-6"
                            >
                                <div>
                                    <label className="mb-1.5 block text-xs font-medium text-foreground">Name</label>
                                    <input
                                        type="text"
                                        value={data.name}
                                        onChange={(e) => setData('name', e.target.value)}
                                        placeholder="prod-01"
                                        className="h-9 w-full rounded-md border border-input bg-card px-3 text-sm text-foreground focus:border-ring focus:outline-none"
                                        required
                                        autoFocus
                                    />
                                    {errors.name && <p className="mt-1 text-xs text-danger">{errors.name}</p>}
                                </div>

                                {!editing?.is_local && (
                                    <div>
                                        <label className="mb-1.5 block text-xs font-medium text-foreground">
                                            Host / IP
                                        </label>
                                        <input
                                            type="text"
                                            value={data.host}
                                            onChange={(e) => setData('host', e.target.value)}
                                            placeholder="203.0.113.10"
                                            className="h-9 w-full rounded-md border border-input bg-card px-3 font-mono text-sm text-foreground focus:border-ring focus:outline-none"
                                            required
                                        />
                                        {errors.host && <p className="mt-1 text-xs text-danger">{errors.host}</p>}
                                    </div>
                                )}

                                <div className="grid grid-cols-2 gap-3">
                                    <div>
                                        <label className="mb-1.5 block text-xs font-medium text-foreground">User</label>
                                        <input
                                            type="text"
                                            value={data.username}
                                            onChange={(e) => setData('username', e.target.value)}
                                            className="h-9 w-full rounded-md border border-input bg-card px-3 font-mono text-sm text-foreground focus:border-ring focus:outline-none"
                                            required
                                        />
                                    </div>
                                    <div>
                                        <label className="mb-1.5 block text-xs font-medium text-foreground">Port</label>
                                        <input
                                            type="number"
                                            value={data.port}
                                            onChange={(e) => setData('port', Number(e.target.value))}
                                            className="h-9 w-full rounded-md border border-input bg-card px-3 font-mono text-sm text-foreground focus:border-ring focus:outline-none"
                                            required
                                        />
                                    </div>
                                    <p className="col-span-2 -mt-1 text-[11px] text-muted-foreground">
                                        Use &quot;root&quot; or a non-root user with passwordless sudo access.
                                    </p>
                                </div>

                                <div>
                                    <label className="mb-1.5 block text-xs font-medium text-foreground">SSH Key</label>
                                    <SearchSelect
                                        searchable
                                        aria-label="SSH Key"
                                        searchPlaceholder="Search SSH keys…"
                                        placeholder="Select an SSH key"
                                        value={String(data.ssh_key_id)}
                                        onValueChange={(v) => setData('ssh_key_id', Number(v))}
                                        options={[
                                            ...(editing?.is_local &&
                                            editing.ssh_key_id &&
                                            !sshKeys.some((k) => k.id === editing.ssh_key_id)
                                                ? [
                                                      {
                                                          value: String(editing.ssh_key_id),
                                                          label: 'Panel-managed key',
                                                          icon: <SshKeyIcon size="sm" />,
                                                      },
                                                  ]
                                                : []),
                                            ...sshKeys.map(sshKeyOption),
                                        ]}
                                    />
                                    {errors.ssh_key_id && (
                                        <p className="mt-1 text-xs text-danger">{errors.ssh_key_id}</p>
                                    )}
                                </div>

                                {!editing && (
                                    <div>
                                        <label className="mb-1.5 block text-xs font-medium text-foreground">
                                            Bootstrap Password (Optional — 1-time SSH key install)
                                        </label>
                                        <input
                                            type="password"
                                            value={data.bootstrap_password}
                                            onChange={(e) => setData('bootstrap_password', e.target.value)}
                                            placeholder="Never stored; installs your public key once"
                                            className="h-9 w-full rounded-md border border-input bg-card px-3 text-sm text-foreground focus:border-ring focus:outline-none"
                                        />
                                    </div>
                                )}

                                {testResult && (
                                    <div
                                        className={`flex items-start gap-2 rounded-lg border px-3 py-2.5 text-xs ${
                                            testResult.ok
                                                ? 'border-success-border bg-success-bg text-success'
                                                : 'border-danger-border bg-danger-bg text-danger'
                                        }`}
                                    >
                                        {testResult.ok ? (
                                            <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" />
                                        ) : (
                                            <XCircle className="mt-0.5 size-3.5 shrink-0" />
                                        )}
                                        <span className="break-words">{testResult.message}</span>
                                    </div>
                                )}
                            </form>

                            <SheetFooter className="justify-between">
                                {!editing?.is_local && (
                                    <TestConnectionButton
                                        testing={testHttp.processing}
                                        onClick={testFormConnection}
                                        disabled={!data.host.trim() || !data.ssh_key_id}
                                    />
                                )}
                                <Button
                                    type="submit"
                                    form="server-create-form"
                                    disabled={processing}
                                    className="ml-auto h-10 px-5"
                                >
                                    {processing
                                        ? editing
                                            ? 'Saving...'
                                            : 'Creating...'
                                        : editing
                                          ? 'Save Changes'
                                          : 'Create'}
                                </Button>
                            </SheetFooter>
                        </>
                    )}
                </SheetContent>
            </Sheet>

            {shownMenu && (
                <div
                    data-closed={contextMenu ? undefined : ''}
                    style={{ top: `${shownMenu.y}px`, left: `${shownMenu.x}px` }}
                    className="popup-pop fixed z-50 w-44 rounded-lg border bg-popover/95 p-1 text-foreground shadow-md backdrop-blur-md"
                    onClick={(e) => e.stopPropagation()}
                >
                    <button
                        type="button"
                        onClick={() => {
                            const srv = shownMenu.server;
                            setContextMenu(null);
                            testConnection(srv.id);
                        }}
                        className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium hover:bg-muted"
                    >
                        <TestConnectionIcon testing={false} />
                        Test connection
                    </button>
                    {!shownMenu.server.is_local && (
                        <button
                            type="button"
                            onClick={() => {
                                const srv = shownMenu.server;
                                setContextMenu(null);
                                openEdit(srv);
                            }}
                            className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium hover:bg-muted"
                        >
                            <Pencil className="size-3.5" />
                            Edit
                        </button>
                    )}
                    <button
                        type="button"
                        onClick={() => {
                            const srv = shownMenu.server;
                            setContextMenu(null);
                            setTerminalServer(srv);
                        }}
                        className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium hover:bg-muted"
                    >
                        <Terminal className="size-3.5" />
                        Terminal
                    </button>
                    <button
                        type="button"
                        onClick={() => {
                            const srv = shownMenu.server;
                            setContextMenu(null);
                            askSetup(srv);
                        }}
                        className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium hover:bg-muted"
                    >
                        <Wrench className="size-3.5" />
                        Setup server
                    </button>
                    {shownMenu.server.latest_setup && (
                        <button
                            type="button"
                            onClick={() => {
                                const srv = shownMenu.server;
                                setContextMenu(null);
                                openSetup(srv, 'logs');
                            }}
                            className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium hover:bg-muted"
                        >
                            <ScrollText className="size-3.5" />
                            Setup logs
                        </button>
                    )}
                    {!shownMenu.server.is_local && (
                        <>
                            <div className="my-1 h-px bg-border" />
                            <button
                                type="button"
                                onClick={() => {
                                    const srv = shownMenu.server;
                                    setContextMenu(null);
                                    requestDelete(srv);
                                }}
                                className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs font-medium text-danger hover:bg-danger-bg"
                            >
                                <Trash2 className="size-3.5" />
                                Delete
                            </button>
                        </>
                    )}
                </div>
            )}

            <ConfirmDialog
                open={!!deleteTarget}
                onClose={() => setDeleteTarget(null)}
                onConfirm={confirmDelete}
                title="Delete Server"
                description={`Are you sure you want to delete "${deleteTarget?.name}" (${deleteTarget?.host})?`}
            />

            <ForceRemoveDialog server={forceTarget} onClose={() => setForceTarget(null)} />

            <SetupSheet request={setup} onClose={() => setSetup(null)} />

            <ServerTerminalModal server={terminalServer} onClose={() => setTerminalServer(null)} />
        </>
    );
}

export default function Servers(props: Parameters<typeof ServersPage>[0]) {
    return <ServersPage key={useActiveWorkspaceKey()} {...props} />;
}
