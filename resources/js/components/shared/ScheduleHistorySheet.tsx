import { router } from '@inertiajs/react';
import { Ban, History, Loader2, ScrollText } from 'lucide-react';
import { useEffect, useState } from 'react';
import { cn } from '../../lib/utils';
import { useRetained } from '../../hooks/useRetained';
import { formatDuration, formatWhen, fullDate } from '../../lib/deployment-format';
import { allStatusesOption, deploymentToneOption } from './OptionIcons';
import { ClearFilters, FilterMenu, Toolbar, ToolbarSearch } from '../ListKit';
import { DotLabel } from '../servers/swarmShared';
import { LogViewer } from '../services/LogViewer';
import { useTailLog } from '../../hooks/useTailLog';
import { Button } from '../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { useRunLogPush } from '../../hooks/useRunLogPush';
import { useInvalidation, useLiveUpdates } from '../../hooks/useLiveUpdates';

interface ScheduleRun {
    id: number;
    status: 'queued' | 'running' | 'succeeded' | 'failed' | 'cancelled';
    started_at: string | null;
    finished_at: string | null;
    exit_code: number | null;
    output: string | null;
    /** Set when `output` is only the end of the run's log. */
    output_start?: number;
    created_at: string;
}

const TONE = {
    queued: 'warning',
    running: 'info',
    succeeded: 'success',
    failed: 'danger',
    cancelled: 'muted',
} as const;

export function isScheduleActive(status: string | null): boolean {
    return status === 'queued' || status === 'running';
}

export function cancelSchedule(scheduleId: number) {
    router.post(`/schedules/${scheduleId}/cancellations`, {}, { preserveScroll: true, preserveState: true });
}

type RunsSchedule = { id: number; name: string; last_status: string | null };

/** Searchable, filterable run history of one schedule; a run's output opens in its own sheet. */
export function ScheduleRuns({
    schedule,
    reloadProp = 'schedules',
    className,
}: {
    schedule: RunsSchedule;
    /** Inertia prop that carries the schedule's `last_status`, refreshed while a run is active. */
    reloadProp?: string;
    className?: string;
}) {
    const [runs, setRuns] = useState<ScheduleRun[]>();
    const [nextToken, setNextToken] = useState<string | null>(null);
    const [older, setOlder] = useState<ScheduleRun[]>([]);
    const [error, setError] = useState('');
    const [logsRunId, setLogsRunId] = useState<number>();
    const [search, setSearch] = useState('');
    const [status, setStatus] = useState('all');
    const { id } = schedule;
    const shown = schedule;
    const active = runs?.some((run) => isScheduleActive(run.status)) || isScheduleActive(schedule.last_status);

    const [grown, setGrown] = useState(0);
    useRunLogPush('schedule', id, () => setGrown((count) => count + 1));
    // A run that starts and ends between two looks leaves `last_status` as it was.
    useInvalidation('schedules', (event) => {
        if (event.id === id) setGrown((count) => count + 1);
    });
    const live = useLiveUpdates();

    useEffect(() => {
        setRuns(undefined);
        setOlder([]);
        setNextToken(null);
        setError('');
        setLogsRunId(undefined);
        setSearch('');
        setStatus('all');
    }, [id]);

    const fetchPage = async (token?: string) => {
        const query = token ? `?page_token=${encodeURIComponent(token)}` : '';
        const response = await fetch(`/schedules/${id}/runs${query}`, {
            headers: { Accept: 'application/json' },
            cache: 'no-store',
        });
        if (!response.ok) throw new Error();
        return (await response.json()) as {
            results: ScheduleRun[];
            next_page_token: string | null;
        };
    };

    useEffect(() => {
        let current = true;
        const load = () =>
            fetchPage()
                .then((page) => {
                    if (!current) return;
                    setRuns(page.results);
                    setNextToken((token) => token ?? page.next_page_token);
                })
                .catch(() => current && setError('Could not load the run history.'));
        void load();
        const timer = active && !live ? window.setInterval(load, 2000) : undefined;
        return () => {
            current = false;
            window.clearInterval(timer);
        };
    }, [id, active, live, schedule.last_status, grown]);

    // The list behind the sheet shows the same status.
    useEffect(() => {
        if (live || !isScheduleActive(schedule.last_status)) return;
        const timer = window.setInterval(() => router.reload({ only: [reloadProp] }), 3000);
        return () => window.clearInterval(timer);
    }, [live, reloadProp, schedule.last_status]);

    const loadOlder = async () => {
        if (!nextToken) return;
        const page = await fetchPage(nextToken);
        setOlder((rows) => [...rows, ...page.results]);
        setNextToken(page.next_page_token);
    };

    const rows = [...(runs ?? []), ...older.filter((run) => !runs?.some((r) => r.id === run.id))];
    const query = search.trim().toLowerCase();
    const filtered = rows.filter(
        (run) =>
            (status === 'all' || run.status === status) &&
            (!query ||
                run.status.includes(query) ||
                String(run.id).includes(query) ||
                (run.output ?? '').toLowerCase().includes(query)),
    );
    const pagination = usePagination(filtered, 'schedule-runs', 25);
    const isFiltered = status !== 'all';
    const logsRun = rows.find((run) => run.id === logsRunId);
    const runLog = useTailLog(
        logsRun ? `/schedules/${id}/runs/${logsRun.id}/log` : null,
        !!logsRun && isScheduleActive(logsRun.status),
        grown,
        { text: logsRun?.output ?? '', start: logsRun?.output_start ?? 0 },
    );

    return (
        <>
            <div className={cn('flex min-h-0 flex-1 flex-col gap-3', className)}>
                {error && <p className="text-xs text-destructive">{error}</p>}
                {!runs && !error && (
                    <p className="flex items-center gap-2 text-xs text-muted-foreground">
                        <Loader2 className="size-3.5 animate-spin" /> Loading…
                    </p>
                )}
                {runs?.length === 0 && (
                    <TableEmpty
                        icon={<History className="size-8" />}
                        title="No runs yet"
                        hint="Runs appear here once the schedule fires."
                    />
                )}
                {rows.length > 0 && (
                    <>
                        <Toolbar>
                            <ToolbarSearch
                                value={search}
                                onChange={setSearch}
                                placeholder="Search runs by status, ID, or output..."
                                shortcut={false}
                            />
                            <FilterMenu
                                title="Status"
                                value={status}
                                onChange={setStatus}
                                options={[
                                    allStatusesOption(),
                                    deploymentToneOption('queued', 'queued'),
                                    deploymentToneOption('running', 'running'),
                                    deploymentToneOption('succeeded', 'success'),
                                    deploymentToneOption('failed', 'failed'),
                                    deploymentToneOption('cancelled', 'cancelled'),
                                ]}
                            />
                            {(search || isFiltered) && (
                                <ClearFilters
                                    onClick={() => {
                                        setSearch('');
                                        setStatus('all');
                                    }}
                                />
                            )}
                        </Toolbar>
                        {filtered.length === 0 ? (
                            <div className="rounded-xl border border-dashed border-border p-12 text-center text-sm text-muted-foreground">
                                No runs match your filters.
                            </div>
                        ) : (
                            <DataTable
                                storageKey="schedule-runs"
                                className="min-h-0 flex-1"
                                head={
                                    <>
                                        <Th first width={150}>
                                            Status
                                        </Th>
                                        <Th width={200}>Started</Th>
                                        <Th width={200}>Finished</Th>
                                        <Th width={110}>Duration</Th>
                                        <Th width={80}>Exit</Th>
                                        <Th align="right" width={88} minWidth={88}>
                                            <span className="sr-only">Actions</span>
                                        </Th>
                                    </>
                                }
                                footer={
                                    <>
                                        {nextToken && (
                                            <div className="flex justify-center border-t border-(--table-edge) p-2">
                                                <Button
                                                    type="button"
                                                    variant="outline"
                                                    size="sm"
                                                    onClick={() => void loadOlder()}
                                                >
                                                    Load older runs
                                                </Button>
                                            </div>
                                        )}
                                        <PaginationFooter pagination={pagination} noun="run" />
                                    </>
                                }
                            >
                                {pagination.paged.map((run) => (
                                    <Tr key={run.id} testId="schedule-run" onClick={() => setLogsRunId(run.id)}>
                                        <Td first>
                                            <DotLabel
                                                tone={TONE[run.status]}
                                                pulse={run.status === 'running'}
                                                className="text-xs capitalize"
                                            >
                                                {run.status}
                                            </DotLabel>
                                        </Td>
                                        <Td muted>
                                            <span title={fullDate(run.started_at ?? run.created_at)}>
                                                {formatWhen(run.started_at)}
                                            </span>
                                        </Td>
                                        <Td muted>
                                            <span title={fullDate(run.finished_at)}>{formatWhen(run.finished_at)}</span>
                                        </Td>
                                        <Td mono muted>
                                            {formatDuration(run.started_at, run.finished_at)}
                                        </Td>
                                        <Td mono muted>
                                            {run.exit_code ?? '—'}
                                        </Td>
                                        <Td align="right" className="gap-1">
                                            {isScheduleActive(run.status) && schedule && (
                                                <Button
                                                    type="button"
                                                    variant="ghost"
                                                    size="icon-sm"
                                                    aria-label="Cancel run"
                                                    title="Cancel run"
                                                    onClick={(event) => {
                                                        event.stopPropagation();
                                                        cancelSchedule(schedule.id);
                                                    }}
                                                >
                                                    <Ban />
                                                </Button>
                                            )}
                                            <Button
                                                type="button"
                                                variant="ghost"
                                                size="icon-sm"
                                                aria-label="View output"
                                                title="View output"
                                                onClick={(event) => {
                                                    event.stopPropagation();
                                                    setLogsRunId(run.id);
                                                }}
                                            >
                                                <ScrollText />
                                            </Button>
                                        </Td>
                                    </Tr>
                                ))}
                            </DataTable>
                        )}
                    </>
                )}
            </div>
            <Sheet open={!!logsRun} onOpenChange={(open) => !open && setLogsRunId(undefined)}>
                <SheetContent side="right" className="overflow-hidden p-0 sm:data-[side=right]:max-w-[820px]">
                    {logsRun && (
                        <>
                            <SheetHeader className="gap-2 pr-14">
                                <div className="flex flex-wrap items-center gap-2.5">
                                    <SheetTitle>Run #{logsRun.id}</SheetTitle>
                                    <DotLabel tone={TONE[logsRun.status]} className="text-xs capitalize">
                                        {logsRun.status}
                                    </DotLabel>
                                </div>
                                <SheetDescription className="flex flex-wrap items-center gap-x-4 gap-y-1">
                                    <span className="font-medium text-foreground">{shown?.name}</span>
                                    <span title={fullDate(logsRun.started_at ?? logsRun.created_at)}>
                                        {formatWhen(logsRun.started_at)}
                                    </span>
                                    <span>{formatDuration(logsRun.started_at, logsRun.finished_at)}</span>
                                    <span className="font-mono">exit {logsRun.exit_code ?? '—'}</span>
                                </SheetDescription>
                            </SheetHeader>
                            <LogViewer
                                key={logsRun.id}
                                logs={runLog.text}
                                older={runLog.older}
                                live={isScheduleActive(logsRun.status)}
                                emptyText={isScheduleActive(logsRun.status) ? 'Waiting for output...' : 'No output.'}
                                className="flex-1"
                            />
                        </>
                    )}
                </SheetContent>
            </Sheet>
        </>
    );
}

export function ScheduleHistorySheet({ schedule, onClose }: { schedule: RunsSchedule | null; onClose: () => void }) {
    const shown = useRetained(schedule);

    return (
        <Sheet open={!!schedule} onOpenChange={(open) => !open && onClose()}>
            <SheetContent side="right" className="sm:data-[side=right]:max-w-[920px]">
                <SheetHeader>
                    <SheetTitle>Run history — {shown?.name}</SheetTitle>
                    <SheetDescription>The last 100 runs are kept. Open a run to read its output.</SheetDescription>
                </SheetHeader>
                {shown && <ScheduleRuns schedule={shown} className="px-6 py-4" />}
            </SheetContent>
        </Sheet>
    );
}
