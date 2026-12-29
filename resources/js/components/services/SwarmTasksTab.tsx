import { router } from '@inertiajs/react';
import {
    Ban,
    CircleCheck,
    CircleDashed,
    CircleDot,
    CirclePlay,
    CirclePlus,
    CircleX,
    Clock,
    Container,
    Download,
    Layers,
    Loader2,
    type LucideIcon,
    MapPin,
    Power,
    RefreshCw,
    Rocket,
    ScrollText,
    Search,
    Server,
    Terminal,
    ThumbsUp,
    Trash2,
    TriangleAlert,
    Undo2,
    Unlink,
} from 'lucide-react';
import { type ReactNode, useCallback, useMemo, useState } from 'react';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { ClearFilters, ConfirmDialog, FilterMenu, SectionHeader, Toolbar, ToolbarSearch } from '../ListKit';
import { ServerTerminalModal } from '../lazy';
import { ServerOptionIcon } from '../OsLogo';
import { DotLabel, type DotTone } from '../ui/dot-label';
import { terminalTarget } from '../shared/compose';
import { Button } from '../ui/button';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { loadSwarmTasks, rollbackSwarm, type SwarmTask, taskSlot } from './swarm/api';
import { isStack, type ServerItem, type ServiceDetail } from './types';
import { SwarmTaskFeed } from '../shared/swarmTaskFeed';

const POLL_MS = 5000;

/** Docker's task states in lifecycle order, which is also the filter's order. */
const TASK_STATES: Record<string, { icon: LucideIcon; tone: DotTone }> = {
    new: { icon: CirclePlus, tone: 'muted' },
    pending: { icon: Clock, tone: 'warning' },
    assigned: { icon: MapPin, tone: 'warning' },
    accepted: { icon: ThumbsUp, tone: 'warning' },
    preparing: { icon: Download, tone: 'warning' },
    ready: { icon: CircleDot, tone: 'warning' },
    starting: { icon: Rocket, tone: 'warning' },
    running: { icon: CirclePlay, tone: 'success' },
    complete: { icon: CircleCheck, tone: 'success' },
    shutdown: { icon: Power, tone: 'muted' },
    failed: { icon: CircleX, tone: 'danger' },
    rejected: { icon: Ban, tone: 'danger' },
    orphaned: { icon: Unlink, tone: 'danger' },
    remove: { icon: Trash2, tone: 'muted' },
};

const STATE_ORDER = Object.keys(TASK_STATES);

const ICON_TONE: Record<DotTone, string> = {
    success: 'text-emerald-500',
    warning: 'text-amber-500',
    danger: 'text-rose-500',
    info: 'text-sky-500',
    muted: 'text-muted-foreground',
};

const taskState = (task: SwarmTask) => task.current_state.trim().split(/\s+/)[0].toLowerCase();

function taskTone(task: SwarmTask): DotTone {
    const state = taskState(task);
    if (task.error && state !== 'running') return 'danger';
    return TASK_STATES[state]?.tone ?? 'muted';
}

function StateIcon({ state }: { state: string }) {
    const { icon: Icon, tone } = TASK_STATES[state] ?? { icon: CircleDashed, tone: 'muted' };
    return <Icon className={cn('size-3.5', ICON_TONE[tone])} />;
}

/** The node's OS logo when it is a panel server with a known OS, else a plain server. */
function NodeIcon({ server }: { server?: ServerItem }) {
    if (!server) return <Server className="size-3.5 text-muted-foreground" />;
    return (
        <span className="flex [&>*]:size-3.5!">
            <ServerOptionIcon server={server} />
        </span>
    );
}

/** A filter row with its live task count at the right edge. */
const countedOption = (value: string, label: string, icon: ReactNode, count: number) => ({
    value,
    label,
    icon,
    detail: String(count),
    inlineDetail: true,
});

const AGE_UNITS: Record<string, string> = {
    second: 's',
    minute: 'm',
    hour: 'h',
    day: 'd',
    week: 'w',
    month: 'mo',
    year: 'y',
};

/** Splits Docker's `Running 6 hours ago` into `Running` and `6h ago`; Docker reports no exact time. */
function splitState(currentState: string): { state: string; since: string } {
    const [state, ...rest] = currentState.trim().split(/\s+/);
    const age = rest.join(' ');
    if (/^less than a second/i.test(age)) return { state, since: 'Just now' };
    const match = age.match(/^(?:about )?(an?|\d+) (second|minute|hour|day|week|month|year)s? ago$/i);
    if (!match) return { state, since: age || '—' };
    const count = /^an?$/i.test(match[1]) ? '1' : match[1];
    return { state, since: `${count}${AGE_UNITS[match[2].toLowerCase()]} ago` };
}

const taskLabel = (task: SwarmTask) => task.name.split('_').slice(1).join('_') || task.name;

interface SwarmTasksTabProps {
    service: ServiceDetail;
    servers: ServerItem[];
}

/** Where each replica runs, with a shell and logs per task and Docker's one-step rollback. */
export function SwarmTasksTab({ service, servers }: SwarmTasksTabProps) {
    const stack = isStack(service);
    const [tasks, setTasks] = useState<SwarmTask[] | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [refreshing, setRefreshing] = useState(false);
    const [search, setSearch] = useState('');
    const [stateFilter, setStateFilter] = useState('all');
    const [node, setNode] = useState('all');
    const [confirming, setConfirming] = useState(false);
    const [rollingBack, setRollingBack] = useState(false);
    const [shellTask, setShellTask] = useState<SwarmTask | null>(null);
    const server = useMemo(() => servers.find((s) => s.id === service.server_id) ?? null, [servers, service.server_id]);

    const refresh = useCallback(async () => {
        const result = await loadSwarmTasks(service.id);
        if (result.ok) {
            setTasks(result.data.filter((task) => task.desired_state.toLowerCase() === 'running'));
            setError(null);
        } else {
            setError(result.message);
        }
    }, [service.id]);

    const reload = async () => {
        setRefreshing(true);
        await refresh();
        setRefreshing(false);
    };

    const nodes = useMemo(
        () => [...new Set((tasks ?? []).map((task) => task.node).filter(Boolean))].sort((a, b) => a.localeCompare(b)),
        [tasks],
    );
    // A chosen node can lose its last task between polls; the filter then falls back to every node.
    const activeNode = nodes.includes(node) ? node : 'all';
    const query = search.trim().toLowerCase();
    const found = (tasks ?? []).filter((task) =>
        [task.id, task.name, task.node, task.current_state, task.image, task.error]
            .join(' ')
            .toLowerCase()
            .includes(query),
    );
    // Each filter counts the rows the search and the other filter leave.
    const inState = found.filter((task) => stateFilter === 'all' || taskState(task) === stateFilter);
    const onNode = found.filter((task) => activeNode === 'all' || task.node === activeNode);
    const visible = inState.filter((task) => onNode.includes(task));

    // Tasks change state between polls, so the chosen state stays listed even at zero.
    const states = [...new Set([...(tasks ?? []).map(taskState), stateFilter])]
        .filter((state) => state && state !== 'all')
        .sort((a, b) => STATE_ORDER.indexOf(a) - STATE_ORDER.indexOf(b));
    const stateOptions = [
        countedOption('all', 'All states', <Layers className="size-3.5" />, onNode.length),
        ...states.map((state) =>
            countedOption(
                state,
                state.charAt(0).toUpperCase() + state.slice(1),
                <StateIcon state={state} />,
                onNode.filter((task) => taskState(task) === state).length,
            ),
        ),
    ];
    const nodeOptions = [
        countedOption('all', 'All nodes', <Layers className="size-3.5" />, inState.length),
        ...nodes.map((name) => {
            const serverId = tasks?.find((task) => task.node === name && task.server_id)?.server_id;
            return countedOption(
                name,
                name,
                <NodeIcon server={servers.find((s) => s.id === serverId)} />,
                inState.filter((task) => task.node === name).length,
            );
        }),
    ];
    const pagination = usePagination(visible, 'service-swarm-tasks');
    const filtered = search !== '' || stateFilter !== 'all' || activeNode !== 'all';

    const rollback = async () => {
        setConfirming(false);
        setRollingBack(true);
        const result = await rollbackSwarm(service.id);
        setRollingBack(false);
        if (!result.ok) toast.error(result.message);
        else toast.success(result.data.converged ? 'Rolled back to the previous version.' : 'Rollback started.');
        void refresh();
    };

    // The shell opens on the clicked replica first, with the other running ones offered beside it.
    const shellTarget = () => {
        const runnable = (tasks ?? []).filter((task) => task.server_id);
        const sorted = [...runnable].sort((a, b) => Number(b.id === shellTask?.id) - Number(a.id === shellTask?.id));
        return {
            ...terminalTarget(service),
            // A stack's task already says which compose service it is.
            ...(stack && { composeServices: [] }),
            swarmTasks: sorted.map((task) => ({
                id: task.id,
                label: `${stack ? taskLabel(task) : taskSlot(task)} · ${task.node}`,
            })),
        };
    };

    // A stack's logs are read per compose service, a replicated service's per replica.
    const openLogs = (task: SwarmTask) => {
        const params = new URLSearchParams({ tab: 'Logs' });
        if (stack) params.set('container', taskLabel(task).split('.')[0]);
        else params.set('replica', taskSlot(task));
        router.visit(`/services/${service.id}?${params}`);
    };

    return (
        <>
            <SwarmTaskFeed
                serviceId={service.id}
                serverIds={[service.server_id, ...(tasks ?? []).map((task) => task.server_id)]}
                pollMs={POLL_MS}
                read={() => void refresh()}
            />
            <div className="flex min-h-0 w-full flex-1 flex-col gap-4" data-testid="swarm-tasks">
                <SectionHeader
                    title="Swarm tasks"
                    description="Where each replica of this service runs."
                    action={
                        // Docker rolls back one Swarm service at a time, and a stack is several.
                        !stack && (
                            <Button
                                type="button"
                                size="icon"
                                variant="outline"
                                className="size-8"
                                aria-label="Roll back to the previous Swarm version"
                                title="Roll back to the previous Swarm version"
                                disabled={rollingBack}
                                onClick={() => setConfirming(true)}
                            >
                                {rollingBack ? (
                                    <Loader2 className="size-3.5 animate-spin" />
                                ) : (
                                    <Undo2 className="size-3.5" />
                                )}
                            </Button>
                        )
                    }
                />
                <Toolbar>
                    <ToolbarSearch
                        value={search}
                        onChange={(value) => {
                            setSearch(value);
                            pagination.setPage(1);
                        }}
                        placeholder="Search tasks…"
                    />
                    <FilterMenu
                        title="State"
                        value={stateFilter}
                        options={stateOptions}
                        onChange={(value) => {
                            setStateFilter(value);
                            pagination.setPage(1);
                        }}
                    />
                    <FilterMenu
                        title="Node"
                        value={activeNode}
                        options={nodeOptions}
                        onChange={(value) => {
                            setNode(value);
                            pagination.setPage(1);
                        }}
                    />
                    {filtered && (
                        <ClearFilters
                            onClick={() => {
                                setSearch('');
                                setStateFilter('all');
                                setNode('all');
                                pagination.setPage(1);
                            }}
                        />
                    )}
                    <Button
                        type="button"
                        size="icon"
                        variant="outline"
                        className="size-8"
                        aria-label="Refresh tasks"
                        title="Refresh"
                        disabled={refreshing}
                        onClick={() => void reload()}
                    >
                        <RefreshCw className={cn('size-3.5', refreshing && 'animate-spin')} />
                    </Button>
                </Toolbar>
                {error ? (
                    <TableEmpty
                        icon={<TriangleAlert className="size-8" strokeWidth={1.5} />}
                        title="Tasks unavailable"
                        hint={error}
                    />
                ) : tasks === null ? (
                    <TableEmpty
                        icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                        title="Reading tasks…"
                    />
                ) : visible.length === 0 ? (
                    <TableEmpty
                        icon={
                            tasks.length === 0 ? (
                                <Layers className="size-8" strokeWidth={1.5} />
                            ) : (
                                <Search className="size-8" strokeWidth={1.5} />
                            )
                        }
                        title={tasks.length === 0 ? 'No task is scheduled' : 'No tasks match'}
                        hint={
                            tasks.length === 0
                                ? 'Deploy the service to start one.'
                                : 'Try a different search or filter.'
                        }
                    />
                ) : (
                    <DataTable
                        storageKey="service-swarm-task-columns"
                        className="min-h-64"
                        minWidth={980}
                        head={
                            <>
                                <Th first width={150} icon={<Layers className="size-3.5" />}>
                                    Task
                                </Th>
                                <Th width={170} icon={<Server className="size-3.5" />}>
                                    Node
                                </Th>
                                <Th width={130}>State</Th>
                                <Th width={120} icon={<Clock className="size-3.5" />}>
                                    Since
                                </Th>
                                <Th icon={<Container className="size-3.5" />}>Image</Th>
                                <Th>Error</Th>
                                <Th width={110} align="right">
                                    Actions
                                </Th>
                            </>
                        }
                        footer={<PaginationFooter pagination={pagination} noun="task" />}
                    >
                        {pagination.paged.map((task) => {
                            const { state, since } = splitState(task.current_state);
                            return (
                                <Tr key={task.id}>
                                    <Td first mono>
                                        <span className="truncate" title={task.name}>
                                            {taskLabel(task)}
                                        </span>
                                    </Td>
                                    <Td mono>
                                        <span className="truncate" title={task.node || undefined}>
                                            {task.node || '—'}
                                        </span>
                                    </Td>
                                    <Td>
                                        <DotLabel tone={taskTone(task)}>{state}</DotLabel>
                                    </Td>
                                    <Td muted>
                                        <span className="truncate" title={task.current_state}>
                                            {since}
                                        </span>
                                    </Td>
                                    <Td mono muted>
                                        <span className="truncate" title={task.image}>
                                            {task.image.split('@')[0]}
                                        </span>
                                    </Td>
                                    <Td muted>
                                        {task.error ? (
                                            <span className="truncate text-destructive" title={task.error}>
                                                {task.error}
                                            </span>
                                        ) : (
                                            '—'
                                        )}
                                    </Td>
                                    <Td align="right">
                                        <div className="flex justify-end gap-1">
                                            <Button
                                                type="button"
                                                size="icon"
                                                variant="ghost"
                                                className="size-7"
                                                aria-label={`Open a shell in ${task.name}`}
                                                title={
                                                    task.server_id
                                                        ? 'Open shell'
                                                        : `Add node ${task.node} as a server to open a shell`
                                                }
                                                disabled={!task.server_id || taskState(task) !== 'running'}
                                                onClick={() => setShellTask(task)}
                                            >
                                                <Terminal className="size-3.5" />
                                            </Button>
                                            <Button
                                                type="button"
                                                size="icon"
                                                variant="ghost"
                                                className="size-7"
                                                aria-label={`Logs of ${task.name}`}
                                                title="Logs"
                                                onClick={() => openLogs(task)}
                                            >
                                                <ScrollText className="size-3.5" />
                                            </Button>
                                        </div>
                                    </Td>
                                </Tr>
                            );
                        })}
                    </DataTable>
                )}
                <ServerTerminalModal
                    server={shellTask ? server : null}
                    container={shellTask ? shellTarget() : undefined}
                    onClose={() => setShellTask(null)}
                />
                <ConfirmDialog
                    open={confirming}
                    onClose={() => setConfirming(false)}
                    onConfirm={() => void rollback()}
                    title="Roll back to the previous Swarm spec?"
                    description="Docker restores the version of this service from before its last update, one step back. Use a deployment rollback to go further."
                    confirmLabel="Roll back"
                />
            </div>
        </>
    );
}
