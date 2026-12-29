import { Link } from '@inertiajs/react';
import {
    Boxes,
    FileJson,
    FolderOpen,
    Loader2,
    Pause,
    Play,
    RotateCw,
    ScrollText,
    ServerOff,
    Square,
    SquareTerminal,
    Trash2,
    Zap,
} from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { ServerTerminalModal } from '../../../lazy';
import { ClearFilters, ConfirmDialog, FilterMenu, RowMenu, ToolbarSearch } from '../../../ListKit';
import type { ContainerTarget } from '../../../ServerTerminalModal';
import { formatUptime, useNow } from '../../../services/containerStates';
import { cn } from '../../../../lib/utils';
import { allOption, dotOption, iconOption } from '../../../shared/OptionIcons';
import { ServiceIcon } from '../../../shared/ServiceIcon';
import { formatContainerMemory, formatCpu } from '../../../shared/serviceStats';
import { Checkbox } from '../../../ui/checkbox';
import { DotLabel, type DotTone } from '../../../ui/dot-label';
import { DropdownMenuItem, DropdownMenuSeparator } from '../../../ui/dropdown';
import {
    CellIcon,
    CellTitle,
    DataTable,
    PaginationFooter,
    RowAction,
    RowActions,
    TableEmpty,
    Td,
    Th,
    Tr,
    usePagination,
} from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import { BulkAction, BulkBar, useBulkRun, useSelection } from './bulk';
import { ContainerSheet, type ContainerSheetTarget } from './ContainerSheet';
import type { DockerViewProps } from './DockerSection';
import { filesApi } from '../files/api';
import { FilesPane } from './FilesPane';
import { OWNER_META, OwnerName } from './resourceParts';
import type {
    ContainerHealth,
    ContainerOperation,
    ContainerState,
    ContainerStats,
    DockerContainer,
    DockerList,
    DockerOwner,
} from './types';
import { useDockerChanges } from './useDockerChanges';

const STATS_EVERY_MS = 5_000;

type StateFilter = 'all' | 'running' | 'stopped';
type OwnerFilter = 'all' | DockerOwner['kind'];

const STATE_FILTERS = [
    allOption<StateFilter>('all', 'All states'),
    { ...dotOption('running', 'Running', 'success'), value: 'running' as const },
    { ...dotOption('stopped', 'Not running', 'danger'), value: 'stopped' as const },
];

const OWNER_FILTERS: ReturnType<typeof allOption<OwnerFilter>>[] = [
    allOption<OwnerFilter>('all', 'All owners'),
    ...(['service', 'system', 'orphan', 'external'] as const).map((kind) =>
        iconOption<OwnerFilter>(kind, OWNER_META[kind].filterLabel, OWNER_META[kind].icon),
    ),
];

const STATES: Record<ContainerState, { tone: DotTone; label: string }> = {
    created: { tone: 'muted', label: 'Created' },
    running: { tone: 'success', label: 'Running' },
    paused: { tone: 'warning', label: 'Paused' },
    restarting: { tone: 'warning', label: 'Restarting' },
    removing: { tone: 'warning', label: 'Removing' },
    exited: { tone: 'danger', label: 'Exited' },
    dead: { tone: 'danger', label: 'Dead' },
};

const HEALTH: Record<ContainerHealth, { tone: DotTone; label: string }> = {
    starting: { tone: 'warning', label: 'Starting' },
    healthy: { tone: 'success', label: 'Healthy' },
    unhealthy: { tone: 'danger', label: 'Unhealthy' },
};

type Action = ContainerOperation | 'remove';

const ACTIONS: Record<Action, string> = {
    start: 'Start',
    stop: 'Stop',
    restart: 'Restart',
    pause: 'Pause',
    unpause: 'Unpause',
    kill: 'Kill',
    remove: 'Remove',
};

/** These interrupt whatever is running, so they ask first even outside a service. */
const DISRUPTIVE: readonly Action[] = ['stop', 'restart', 'kill', 'remove'];

const isLive = (state: ContainerState) => state === 'running' || state === 'paused' || state === 'restarting';

/** The panel's own containers are never changed from here, whatever the server says about them. */
function lockReason(container: DockerContainer): string | null {
    return container.locked ?? (container.owner.kind === 'system' ? 'OpenOxide runs on this container' : null);
}

type BulkKind = 'start' | 'stop' | 'restart' | 'remove';

const BULK: Record<BulkKind, { done: string; applies: (c: DockerContainer) => boolean }> = {
    start: { done: 'started', applies: (c) => !isLive(c.state) && c.state !== 'removing' },
    stop: { done: 'stopped', applies: (c) => isLive(c.state) },
    restart: { done: 'restarted', applies: (c) => c.state !== 'removing' },
    remove: { done: 'removed', applies: (c) => c.state !== 'removing' },
};

const BULK_ICONS: Record<BulkKind, typeof Play> = { start: Play, stop: Square, restart: RotateCw, remove: Trash2 };

function Uptime({ container }: { container: DockerContainer }) {
    const now = useNow();
    const startedAt = container.started_at ? Date.parse(container.started_at) : Number.NaN;
    if (container.state !== 'running' || Number.isNaN(startedAt)) return '—';
    return <span title={new Date(startedAt).toLocaleString()}>{formatUptime(now - startedAt)}</span>;
}

/** CPU and memory arrive on their own, so the list never waits for them. */
function useContainerStats(serverId: number, active: boolean) {
    const { result, loading, reload } = useInspection<DockerList<ContainerStats>>(
        `/servers/${serverId}/docker/container-stats`,
        active,
        { revalidate: true },
    );

    useEffect(() => {
        if (!active || loading) return;
        const timer = window.setInterval(() => {
            if (!document.hidden) reload();
        }, STATS_EVERY_MS);
        return () => window.clearInterval(timer);
    }, [active, loading, reload]);

    return useMemo(
        () => new Map(result?.state === 'ready' ? result.report.items.map((item) => [item.id, item]) : []),
        [result],
    );
}

export function ContainersTable({
    server,
    active,
    preload,
    toolbar,
    header,
    titleSlot,
    drilled,
    onDrill,
    onBack,
}: DockerViewProps) {
    const { result, loading, reload } = useInspection<DockerList<DockerContainer>>(
        `/servers/${server.id}/docker/containers`,
        active,
        { preload, revalidate: true },
    );
    const stats = useContainerStats(server.id, active);
    const changes = useDockerChanges(server.id, reload);
    const [search, setSearch] = useState('');
    const [state, setState] = useState<StateFilter>('all');
    const [owner, setOwner] = useState<OwnerFilter>('all');
    const [asking, setAsking] = useState<{ container: DockerContainer; action: Action } | null>(null);
    const [removeVolumes, setRemoveVolumes] = useState(false);
    const [sheet, setSheet] = useState<ContainerSheetTarget | null>(null);
    const [terminal, setTerminal] = useState<ContainerTarget | null>(null);

    const containers = result?.state === 'ready' ? result.report.items : [];
    const query = search.trim().toLowerCase();
    const browsed = containers.find((container) => container.id === drilled);
    const files = useMemo(
        () =>
            drilled === null
                ? null
                : filesApi(`/servers/${server.id}/docker/containers/${encodeURIComponent(drilled)}/files`),
        [server.id, drilled],
    );
    const rows = containers
        .filter(
            (c) =>
                (state === 'all' || (state === 'running') === (c.state === 'running')) &&
                (owner === 'all' || c.owner.kind === owner) &&
                `${c.name} ${c.image} ${c.owner.kind === 'service' ? c.owner.name : ''}`.toLowerCase().includes(query),
        )
        .sort((a, b) => a.name.localeCompare(b.name));
    const pagination = usePagination(rows, 'server-docker-containers');
    const filtered = search !== '' || state !== 'all' || owner !== 'all';
    const selection = useSelection(rows, pagination.paged, (c) => c.id);
    const bulk = useBulkRun(server.id, () => {
        selection.clear();
        reload();
    });
    const [bulkAsking, setBulkAsking] = useState<BulkKind | null>(null);
    const eligible = (kind: BulkKind) => selection.picked.filter((c) => !lockReason(c) && BULK[kind].applies(c));
    const runBulk = (kind: BulkKind) => {
        const chosen = eligible(kind);
        void bulk.run(
            BULK[kind].done,
            chosen.map((c) => {
                const path = `/containers/${encodeURIComponent(c.id)}`;
                if (kind !== 'remove') return ['post', `${path}/operations`, { operation: kind }];
                const query = new URLSearchParams({ force: String(isLive(c.state)), volumes: String(removeVolumes) });
                return ['delete', `${path}?${query}`];
            }),
            selection.picked.length - chosen.length,
        );
    };
    /** Starting disturbs nothing, so it only asks when a service owns one of them. */
    const requestBulk = (kind: BulkKind) => {
        setRemoveVolumes(false);
        if (kind !== 'start' || eligible(kind).some((c) => c.owner.kind === 'service')) setBulkAsking(kind);
        else runBulk(kind);
    };

    const apply = (container: DockerContainer, action: Action) => {
        if (action === 'remove') {
            changes.remove(container.id, { force: isLive(container.state), volumes: removeVolumes });
        } else {
            changes.operate(container.id, action);
        }
    };
    const request = (container: DockerContainer, action: Action) => {
        if (container.owner.kind === 'service' || DISRUPTIVE.includes(action)) {
            setRemoveVolumes(false);
            setAsking({ container, action });
        } else {
            apply(container, action);
        }
    };

    const managed = asking?.container.owner.kind === 'service' ? asking.container.owner : null;

    return (
        <>
            {drilled !== null && (
                <FilesPane
                    parent="Containers"
                    name={browsed?.name ?? drilled}
                    titleSlot={titleSlot}
                    detail={browsed ? `Container · ${browsed.image}` : 'Container'}
                    place="container"
                    // Waits for the name, so the manager is not opened twice.
                    api={result === null ? null : files}
                    problem={null}
                    active={active}
                    onBack={onBack}
                />
            )}
            {/* Kept while drilled, so search and page are as they were left. */}
            <div className={cn('flex min-h-0 flex-1 flex-col gap-3', drilled !== null && 'hidden')}>
                {toolbar(
                    <>
                        <ToolbarSearch
                            value={search}
                            onChange={(value) => {
                                setSearch(value);
                                pagination.setPage(1);
                            }}
                            placeholder="Search containers…"
                        />
                        <FilterMenu
                            title="State"
                            value={state}
                            options={STATE_FILTERS}
                            onChange={(value) => {
                                setState(value);
                                pagination.setPage(1);
                            }}
                        />
                        <FilterMenu
                            title="Owner"
                            value={owner}
                            options={OWNER_FILTERS}
                            onChange={(value) => {
                                setOwner(value);
                                pagination.setPage(1);
                            }}
                        />
                        {filtered && (
                            <ClearFilters
                                onClick={() => {
                                    setSearch('');
                                    setState('all');
                                    setOwner('all');
                                    pagination.setPage(1);
                                }}
                            />
                        )}
                    </>,
                )}
                {header({
                    loading,
                    onRefresh: () => {
                        selection.clear();
                        reload();
                    },
                })}

                {result === null ? (
                    <TableEmpty
                        className="appear-late flex-1"
                        icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                        title="Asking the server…"
                        hint="This can take a few seconds."
                    />
                ) : result.state === 'unavailable' ? (
                    <TableEmpty
                        className="flex-1"
                        icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                        title="Containers could not be read"
                        hint={result.reason}
                    />
                ) : rows.length === 0 ? (
                    <TableEmpty
                        className="flex-1"
                        icon={<Boxes className="size-8" strokeWidth={1.5} />}
                        title={containers.length === 0 ? 'No containers' : 'No containers match'}
                        hint={
                            containers.length === 0
                                ? 'Every Docker container on this server appears here.'
                                : 'Try a different search or filter.'
                        }
                    />
                ) : (
                    <DataTable
                        storageKey="server-docker-container-columns-select"
                        minWidth={1036}
                        className="min-h-64"
                        head={
                            <>
                                {selection.head}
                                <Th>Name</Th>
                                <Th width={120}>State</Th>
                                <Th width={120}>Health</Th>
                                <Th className="max-[1700px]:hidden">Image</Th>
                                <Th width={180} className="max-[1500px]:hidden">
                                    Ports
                                </Th>
                                <Th width={90} align="right">
                                    CPU
                                </Th>
                                <Th width={150} align="right">
                                    Memory
                                </Th>
                                <Th width={110} className="max-[1400px]:hidden">
                                    Uptime
                                </Th>
                                <Th width={140} className="max-lg:hidden">
                                    Owner
                                </Th>
                                <Th width={120}>Actions</Th>
                            </>
                        }
                        footer={
                            <>
                                <BulkBar
                                    count={selection.picked.length}
                                    running={bulk.running}
                                    onClear={selection.clear}
                                >
                                    {(Object.keys(BULK) as BulkKind[]).map((kind) => {
                                        const Icon = BULK_ICONS[kind];
                                        return (
                                            <BulkAction
                                                key={kind}
                                                label={ACTIONS[kind]}
                                                icon={<Icon />}
                                                eligible={eligible(kind).length}
                                                running={bulk.running}
                                                danger={kind === 'remove'}
                                                onClick={() => requestBulk(kind)}
                                            />
                                        );
                                    })}
                                </BulkBar>
                                <PaginationFooter pagination={pagination} noun="container" />
                            </>
                        }
                    >
                        {pagination.paged.map((c) => {
                            const usage = c.state === 'running' ? stats.get(c.id) : undefined;
                            const locked = lockReason(c);
                            const busy = changes.processing || bulk.running;
                            const running = c.state === 'running';
                            const paused = c.state === 'paused';
                            const toggle: Action = paused ? 'unpause' : isLive(c.state) ? 'stop' : 'start';
                            const label = (action: Action) =>
                                locked ? `${ACTIONS[action]}: ${locked}` : `${ACTIONS[action]} ${c.name}`;

                            return (
                                <Tr key={c.id} onClick={() => setSheet({ container: c, tab: 'logs' })}>
                                    {selection.cell(c, c.name)}
                                    <Td>
                                        <CellTitle
                                            icon={
                                                <CellIcon>
                                                    <ServiceIcon
                                                        service={{ kind: 'compose', name: c.name, image: c.image }}
                                                        className="size-4.5"
                                                        bundledOnly
                                                    />
                                                </CellIcon>
                                            }
                                            title={<span title={c.name}>{c.name}</span>}
                                        />
                                    </Td>
                                    <Td>
                                        <DotLabel tone={STATES[c.state].tone}>{STATES[c.state].label}</DotLabel>
                                    </Td>
                                    <Td>
                                        {c.health ? (
                                            <DotLabel tone={HEALTH[c.health].tone} pulse={c.health === 'starting'}>
                                                {HEALTH[c.health].label}
                                            </DotLabel>
                                        ) : (
                                            <span className="text-muted-foreground">—</span>
                                        )}
                                    </Td>
                                    <Td className="max-[1700px]:hidden" mono muted>
                                        <span className="truncate" title={c.image}>
                                            {c.image}
                                        </span>
                                    </Td>
                                    <Td className="max-[1500px]:hidden" mono muted>
                                        <span className="truncate" title={c.ports.join('\n')}>
                                            {c.ports.join(', ') || '—'}
                                        </span>
                                    </Td>
                                    <Td align="right" mono>
                                        {usage?.cpu_percent == null ? '—' : formatCpu(usage.cpu_percent)}
                                    </Td>
                                    <Td align="right" mono>
                                        {usage?.mem_used == null
                                            ? '—'
                                            : formatContainerMemory(usage.mem_used, usage.mem_limit)}
                                    </Td>
                                    <Td className="max-[1400px]:hidden" mono muted>
                                        <Uptime container={c} />
                                    </Td>
                                    <Td className="max-lg:hidden">
                                        <OwnerName owner={c.owner} />
                                    </Td>
                                    <Td>
                                        <RowActions>
                                            <RowAction
                                                label={label(toggle)}
                                                disabled={busy || locked !== null}
                                                onClick={() => request(c, toggle)}
                                            >
                                                {changes.pending === c.id ? (
                                                    <Loader2 className="size-3.5 animate-spin" />
                                                ) : toggle === 'stop' ? (
                                                    <Square className="size-3.5" />
                                                ) : (
                                                    <Play className="size-3.5" />
                                                )}
                                            </RowAction>
                                            <RowAction
                                                label={label('restart')}
                                                disabled={busy || locked !== null}
                                                onClick={() => request(c, 'restart')}
                                            >
                                                <RotateCw className="size-3.5" />
                                            </RowAction>
                                            <RowMenu label={c.name}>
                                                <DropdownMenuItem
                                                    className="gap-2 text-xs"
                                                    aria-label={`Logs of ${c.name}`}
                                                    onClick={() => setSheet({ container: c, tab: 'logs' })}
                                                >
                                                    <ScrollText className="size-3.5" /> Logs
                                                </DropdownMenuItem>
                                                <DropdownMenuItem
                                                    className="gap-2 text-xs data-disabled:pointer-events-auto"
                                                    disabled={!running}
                                                    title={
                                                        running ? `Terminal in ${c.name}` : 'Terminal needs it running'
                                                    }
                                                    onClick={() =>
                                                        setTerminal({
                                                            source: 'docker',
                                                            id: c.id,
                                                            name: c.name,
                                                            containerName: c.name,
                                                        })
                                                    }
                                                >
                                                    <SquareTerminal className="size-3.5" /> Terminal
                                                </DropdownMenuItem>
                                                <DropdownMenuItem
                                                    className="gap-2 text-xs"
                                                    aria-label={`Browse files of ${c.name}`}
                                                    onClick={() => onDrill(c.id)}
                                                >
                                                    <FolderOpen className="size-3.5" /> Browse files
                                                </DropdownMenuItem>
                                                <DropdownMenuItem
                                                    className="gap-2 text-xs"
                                                    onClick={() => setSheet({ container: c, tab: 'inspect' })}
                                                >
                                                    <FileJson className="size-3.5" /> Inspect
                                                </DropdownMenuItem>
                                                <DropdownMenuSeparator />
                                                <DropdownMenuItem
                                                    className="gap-2 text-xs"
                                                    disabled={busy || locked !== null || !(running || paused)}
                                                    onClick={() => request(c, paused ? 'unpause' : 'pause')}
                                                >
                                                    <Pause className="size-3.5" /> {paused ? 'Unpause' : 'Pause'}
                                                </DropdownMenuItem>
                                                {paused && (
                                                    <DropdownMenuItem
                                                        className="gap-2 text-xs"
                                                        disabled={busy || locked !== null}
                                                        onClick={() => request(c, 'stop')}
                                                    >
                                                        <Square className="size-3.5" /> Stop
                                                    </DropdownMenuItem>
                                                )}
                                                <DropdownMenuItem
                                                    variant="destructive"
                                                    className="gap-2 text-xs"
                                                    disabled={busy || locked !== null || !isLive(c.state)}
                                                    onClick={() => request(c, 'kill')}
                                                >
                                                    <Zap className="size-3.5" /> Kill
                                                </DropdownMenuItem>
                                                <DropdownMenuItem
                                                    variant="destructive"
                                                    className="gap-2 text-xs"
                                                    disabled={busy || locked !== null}
                                                    onClick={() => request(c, 'remove')}
                                                >
                                                    <Trash2 className="size-3.5" /> Remove
                                                </DropdownMenuItem>
                                            </RowMenu>
                                        </RowActions>
                                    </Td>
                                </Tr>
                            );
                        })}
                    </DataTable>
                )}

                <ContainerSheet serverId={server.id} target={sheet} onClose={() => setSheet(null)} />
                <ServerTerminalModal
                    server={terminal ? server : null}
                    container={terminal}
                    onClose={() => setTerminal(null)}
                />
                <ConfirmDialog
                    open={bulkAsking !== null}
                    onClose={() => setBulkAsking(null)}
                    onConfirm={() => {
                        if (bulkAsking) runBulk(bulkAsking);
                    }}
                    title={bulkAsking ? `${ACTIONS[bulkAsking]} containers` : ''}
                    confirmLabel={bulkAsking ? ACTIONS[bulkAsking] : undefined}
                    tone={bulkAsking && bulkAsking !== 'start' ? 'destructive' : 'default'}
                    description={
                        bulkAsking
                            ? `${ACTIONS[bulkAsking]} ${eligible(bulkAsking).length} of ${selection.picked.length} selected on ${server.name}? The rest are skipped.${
                                  bulkAsking === 'remove' ? ' Running ones are forced out.' : ''
                              }`
                            : ''
                    }
                >
                    {bulkAsking && eligible(bulkAsking).some((c) => c.owner.kind === 'service') && (
                        <p role="alert" className="mt-3 text-xs/relaxed text-warning">
                            Some belong to services. Changing them here skips the deploy lock and status of those
                            services.
                        </p>
                    )}
                    {bulkAsking === 'remove' && (
                        <label className="mt-3 flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                            <Checkbox
                                checked={removeVolumes}
                                onCheckedChange={(next) => setRemoveVolumes(next === true)}
                            />
                            Also remove their anonymous volumes
                        </label>
                    )}
                </ConfirmDialog>
                <ConfirmDialog
                    open={asking !== null}
                    onClose={() => setAsking(null)}
                    onConfirm={() => {
                        if (asking) apply(asking.container, asking.action);
                    }}
                    title={asking ? `${ACTIONS[asking.action]} container` : ''}
                    confirmLabel={asking ? ACTIONS[asking.action] : undefined}
                    tone={asking && DISRUPTIVE.includes(asking.action) ? 'destructive' : 'default'}
                    description={
                        asking
                            ? `${ACTIONS[asking.action]} ${asking.container.name} on ${server.name}?${
                                  asking.action === 'remove' && isLive(asking.container.state)
                                      ? ' It is still running and will be forced out.'
                                      : ''
                              }`
                            : ''
                    }
                >
                    {managed && (
                        <p role="alert" className="mt-3 text-xs/relaxed text-warning">
                            This container belongs to the service{' '}
                            <Link href={`/services/${managed.id}`} className="font-medium underline">
                                {managed.name}
                            </Link>
                            . Changing it here skips the service's deploy lock and status, so the service page can be
                            wrong until it is deployed or restarted there.
                        </p>
                    )}
                    {asking?.action === 'remove' && (
                        <label className="mt-3 flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                            <Checkbox
                                checked={removeVolumes}
                                onCheckedChange={(next) => setRemoveVolumes(next === true)}
                            />
                            Also remove its anonymous volumes
                        </label>
                    )}
                </ConfirmDialog>
            </div>
        </>
    );
}
