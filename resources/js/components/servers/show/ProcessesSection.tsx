import {
    ArrowDownWideNarrow,
    Cpu,
    Hash,
    MemoryStick,
    Pause,
    Play,
    PlugZap,
    RefreshCw,
    TriangleAlert,
    Type,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, ToolbarButton, ToolbarMenu, ToolbarSearch } from '../../ListKit';
import { iconOption } from '../../shared/OptionIcons';
import { Button } from '../../ui/button';
import { TableEmpty } from '../../ui/table';
import { Segments } from './FirewallControls';
import {
    dangerWarning,
    type ProcessEntry,
    type ProcessSort,
    type ScopeFilter,
    scopeCounts,
    type Signal,
    visibleProcesses,
} from './processes/processes';
import { ProcessTable, ProcessTableLoading } from './processes/ProcessTable';
import { ProcessVitals } from './processes/ProcessVitals';
import { type ProcessFailure, useProcesses } from './processes/useProcesses';
import { useSignal } from './processes/useSignal';

const SORT_OPTIONS = [
    iconOption<ProcessSort>('cpu', 'CPU', Cpu),
    iconOption<ProcessSort>('memory', 'RAM', MemoryStick),
    iconOption<ProcessSort>('pid', 'PID', Hash),
    iconOption<ProcessSort>('name', 'Name', Type),
];

const SCOPE_OPTIONS: { value: ScopeFilter; label: string; title?: string }[] = [
    { value: 'all', label: 'All' },
    { value: 'user', label: 'User', title: 'Outside containers and the kernel' },
    { value: 'docker', label: 'Docker', title: 'Inside containers' },
];

const SIGNALS = {
    term: { title: 'Terminate process?', label: 'Terminate', effect: 'SIGTERM asks for a clean shutdown.' },
    kill: {
        title: 'Force kill process?',
        label: 'Force kill',
        effect: 'SIGKILL takes effect at once; unsaved work is lost.',
    },
} as const;

interface Pending {
    signal: Signal;
    /** As they were when asked, so a refresh cannot change what is confirmed. */
    processes: ProcessEntry[];
    /** Set when they are the ticked rows, which are unticked once confirmed. */
    unselect?: () => void;
}

function confirmation({ signal, processes, unselect }: Pending) {
    const { title, label, effect } = SIGNALS[signal];
    const [first] = processes;
    if (!unselect) {
        return { title, label, description: `${first.name} (PID ${first.pid}, ${first.user}). ${effect}` };
    }
    const count = processes.length === 1 ? '1 process' : `${processes.length} processes`;
    return { title: `${label} ${count}?`, label, description: `${count} selected. ${effect}` };
}

/** Mounted only while the section is open, which is what ends the polling. */
export function ProcessesSection({ serverId, headerSlot }: { serverId: number; headerSlot: HTMLElement | null }) {
    const [live, setLive] = useState(true);
    const [search, setSearch] = useState('');
    const [scope, setScope] = useState<ScopeFilter>('all');
    const [sort, setSort] = useState<ProcessSort>('cpu');
    const [pending, setPending] = useState<Pending | null>(null);
    const { table, failure, loading, reload } = useProcesses(serverId, live);
    const signal = useSignal(serverId, reload);
    const asked = pending && confirmation(pending);
    const warning = pending && dangerWarning(pending.processes);

    const counts = useMemo(() => scopeCounts(table?.processes ?? []), [table]);
    const rows = useMemo(
        () => visibleProcesses(table?.processes ?? [], search, scope, sort),
        [table, search, scope, sort],
    );
    // While live, a spinner every two seconds would only flicker.
    const refreshing = loading && (!live || failure !== null);

    return (
        <div className="-m-1 flex min-h-0 flex-1 flex-col gap-4 p-1">
            {headerSlot &&
                createPortal(
                    <>
                        {table && <ProcessVitals table={table} live={live} stale={failure !== null} />}
                        <ToolbarButton
                            icon={live ? Pause : Play}
                            aria-label={live ? 'Pause live refresh' : 'Resume live refresh'}
                            title={live ? 'Pause live refresh' : 'Resume live refresh'}
                            aria-pressed={!live}
                            onClick={() => setLive(!live)}
                            className="size-8 justify-center p-0"
                        />
                        <ToolbarButton
                            icon={RefreshCw}
                            aria-label="Refresh"
                            title="Refresh"
                            disabled={refreshing}
                            onClick={reload}
                            className={cn('size-8 justify-center p-0', refreshing && '[&_svg]:animate-spin')}
                        />
                    </>,
                    headerSlot,
                )}

            <div className="flex shrink-0 flex-wrap items-center gap-2">
                <Segments
                    label="Filter"
                    value={scope}
                    onChange={setScope}
                    className="h-8"
                    buttonClassName="px-3 max-sm:px-2.5"
                    options={SCOPE_OPTIONS.map(({ value, label, title }) => ({
                        value,
                        title,
                        label: (
                            <>
                                {label}
                                {(table || failure) && (
                                    <span className="font-normal text-muted-foreground tabular-nums">
                                        {counts[value]}
                                    </span>
                                )}
                            </>
                        ),
                    }))}
                />
                {/* Beside the filter on narrow screens; wider screens sort from the column headers. */}
                <div className="ml-auto lg:hidden">
                    <ToolbarMenu
                        title="Sort"
                        icon={ArrowDownWideNarrow}
                        value={sort}
                        options={SORT_OPTIONS}
                        onChange={setSort}
                    />
                </div>
                <ToolbarSearch
                    value={search}
                    onChange={setSearch}
                    placeholder="Search name, command, user or PID…"
                    clearable
                />
            </div>

            {table && failure && (
                <p role="status" className="flex shrink-0 items-center gap-1.5 text-xs text-warning">
                    <TriangleAlert aria-hidden className="size-3.5 shrink-0" />
                    {failure.message} Showing the last reading.
                </p>
            )}

            {table ? (
                <ProcessTable
                    rows={rows}
                    memTotal={table.mem_total}
                    cpuPending={table.cpu_pending ?? false}
                    sort={sort}
                    onSort={setSort}
                    filtered={search !== '' || scope !== 'all'}
                    busy={signal.running}
                    onSignal={(kind, processes, unselect) => setPending({ signal: kind, processes, unselect })}
                    onClearFilters={() => {
                        setSearch('');
                        setScope('all');
                    }}
                />
            ) : failure ? (
                <Unavailable failure={failure} loading={loading} onRetry={reload} />
            ) : (
                <ProcessTableLoading sort={sort} onSort={setSort} />
            )}

            {table && table.total > table.processes.length && (
                <p className="shrink-0 text-xs text-muted-foreground">
                    Showing the {table.processes.length} heaviest of {table.total} processes by CPU and memory.
                </p>
            )}

            <ConfirmDialog
                open={pending !== null}
                onClose={() => setPending(null)}
                onConfirm={() => {
                    if (!pending) return;
                    pending.unselect?.();
                    void signal.send(pending.signal, pending.processes);
                }}
                title={asked?.title ?? ''}
                description={asked?.description ?? ''}
                confirmLabel={asked?.label ?? ''}
            >
                {warning && (
                    <p
                        role="alert"
                        className="mt-3 flex gap-2 rounded-md bg-danger-bg px-3 py-2 text-xs leading-relaxed text-danger"
                    >
                        <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                        <span>{warning}</span>
                    </p>
                )}
            </ConfirmDialog>
        </div>
    );
}

const BLOCKED_TITLES = {
    agent_required: 'Agent is not set up',
    agent_update_required: 'Agent update required',
};

function Unavailable({
    failure,
    loading,
    onRetry,
}: {
    failure: ProcessFailure;
    loading: boolean;
    onRetry: () => void;
}) {
    return (
        <TableEmpty
            className="flex-1"
            icon={<PlugZap className="size-8" strokeWidth={1.5} />}
            title={failure.blocked ? BLOCKED_TITLES[failure.blocked] : 'Processes unavailable'}
            hint={failure.message}
            action={
                <Button type="button" variant="outline" size="sm" disabled={loading} onClick={onRetry}>
                    Try again
                </Button>
            }
        />
    );
}
