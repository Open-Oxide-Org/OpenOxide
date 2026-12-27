import { router } from '@inertiajs/react';
import { Ban, History, ScrollText } from 'lucide-react';
import { useEffect, useState } from 'react';
import { formatDuration, formatWhen, fullDate } from '../../lib/deployment-format';
import { ClearFilters, FilterMenu, Toolbar, ToolbarSearch } from '../ListKit';
import { DotLabel } from '../servers/swarmShared';
import { LogViewer } from '../services/LogViewer';
import { allStatusesOption, deploymentToneOption } from '../shared/OptionIcons';
import { Button } from '../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../ui/table';
import { isRunActive, type RunStatus, type StepStatus, type WorkflowRun } from './types';

const RUN_TONE = {
    queued: 'warning',
    running: 'info',
    waiting: 'warning',
    succeeded: 'success',
    failed: 'danger',
    cancelled: 'muted',
} as const;

const STEP_TONE = {
    pending: 'muted',
    running: 'info',
    waiting: 'warning',
    succeeded: 'success',
    failed: 'danger',
    skipped: 'muted',
} as const satisfies Record<StepStatus, string>;

export function cancelRun(runId: number) {
    router.post(`/workflow-runs/${runId}/cancel`, {}, { preserveScroll: true, preserveState: true });
}

function useRunLog(run: WorkflowRun | undefined) {
    const [output, setOutput] = useState('');
    const id = run?.id;
    const signature = run ? `${run.status}:${run.steps.map((step) => step.status).join()}` : '';

    useEffect(() => {
        setOutput('');
    }, [id]);

    useEffect(() => {
        if (id === undefined) return;
        let current = true;
        const load = () =>
            fetch(`/workflow-runs/${id}/log`, {
                headers: { Accept: 'application/json' },
                cache: 'no-store',
            })
                .then((response) => (response.ok ? response.json() : null))
                .then((body: { output?: string } | null) => current && body && setOutput(body.output ?? ''))
                .catch(() => undefined);
        void load();
        return () => {
            current = false;
        };
    }, [id, signature]);

    return output;
}

/** Searchable, filterable run history of one workflow; a run's output opens in a side sheet. */
export function WorkflowRuns({ runs, nodeNames }: { runs: WorkflowRun[]; nodeNames: Record<string, string> }) {
    const [search, setSearch] = useState('');
    const [status, setStatus] = useState<'all' | RunStatus>('all');
    const [openId, setOpenId] = useState<number>();
    const query = search.trim().toLowerCase();
    const filtered = runs.filter(
        (run) =>
            (status === 'all' || run.status === status) &&
            (!query ||
                run.status.includes(query) ||
                String(run.id).includes(query) ||
                run.trigger_kind.includes(query)),
    );
    const pagination = usePagination(filtered, 'workflow-runs', 25);
    const open = runs.find((run) => run.id === openId);
    const output = useRunLog(open);

    if (runs.length === 0) {
        return (
            <TableEmpty
                icon={<History className="size-8" />}
                title="No runs yet"
                hint="Runs appear here once the workflow is triggered."
            />
        );
    }

    return (
        <>
            <div className="flex min-h-0 flex-1 flex-col gap-3">
                <Toolbar>
                    <ToolbarSearch
                        value={search}
                        onChange={setSearch}
                        placeholder="Search runs by status, ID, or trigger..."
                        shortcut={false}
                    />
                    <FilterMenu
                        title="Status"
                        value={status}
                        onChange={setStatus}
                        options={[
                            { ...allStatusesOption(), value: 'all' as const },
                            {
                                ...deploymentToneOption('queued', 'queued'),
                                value: 'queued' as const,
                            },
                            {
                                ...deploymentToneOption('running', 'running'),
                                value: 'running' as const,
                            },
                            {
                                ...deploymentToneOption('waiting', 'queued'),
                                label: 'Waiting',
                                value: 'waiting' as const,
                            },
                            {
                                ...deploymentToneOption('succeeded', 'success'),
                                value: 'succeeded' as const,
                            },
                            {
                                ...deploymentToneOption('failed', 'failed'),
                                value: 'failed' as const,
                            },
                            {
                                ...deploymentToneOption('cancelled', 'cancelled'),
                                value: 'cancelled' as const,
                            },
                        ]}
                    />
                    {(search || status !== 'all') && (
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
                        storageKey="workflow-runs"
                        className="min-h-0 flex-1"
                        head={
                            <>
                                <Th first width={90}>
                                    Run
                                </Th>
                                <Th width={140}>Status</Th>
                                <Th width={110}>Trigger</Th>
                                <Th width={110}>Steps</Th>
                                <Th width={200}>Started</Th>
                                <Th width={110}>Duration</Th>
                                <Th align="right" width={88} minWidth={88}>
                                    <span className="sr-only">Actions</span>
                                </Th>
                            </>
                        }
                        footer={<PaginationFooter pagination={pagination} noun="run" />}
                    >
                        {pagination.paged.map((run) => {
                            const done = run.steps.filter(
                                (step) =>
                                    step.status !== 'pending' && step.status !== 'running' && step.status !== 'waiting',
                            );
                            return (
                                <Tr key={run.id} testId="workflow-run" onClick={() => setOpenId(run.id)}>
                                    <Td first mono>
                                        #{run.id}
                                    </Td>
                                    <Td>
                                        <DotLabel
                                            tone={RUN_TONE[run.status]}
                                            pulse={run.status === 'running'}
                                            className="text-xs capitalize"
                                        >
                                            {run.status}
                                        </DotLabel>
                                    </Td>
                                    <Td muted>
                                        <span className="capitalize">{run.trigger_kind.replace('_', ' ')}</span>
                                    </Td>
                                    <Td mono muted>
                                        {run.steps.length ? `${done.length}/${run.steps.length}` : '—'}
                                    </Td>
                                    <Td muted>
                                        <span title={fullDate(run.started_at ?? run.created_at)}>
                                            {formatWhen(run.started_at ?? run.created_at)}
                                        </span>
                                    </Td>
                                    <Td mono muted>
                                        {formatDuration(run.started_at, run.finished_at)}
                                    </Td>
                                    <Td align="right" className="gap-1">
                                        {isRunActive(run.status) && (
                                            <Button
                                                type="button"
                                                variant="ghost"
                                                size="icon-sm"
                                                aria-label="Cancel run"
                                                title="Cancel run"
                                                onClick={(event) => {
                                                    event.stopPropagation();
                                                    cancelRun(run.id);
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
                                                setOpenId(run.id);
                                            }}
                                        >
                                            <ScrollText />
                                        </Button>
                                    </Td>
                                </Tr>
                            );
                        })}
                    </DataTable>
                )}
            </div>
            <Sheet open={!!open} onOpenChange={(next) => !next && setOpenId(undefined)}>
                <SheetContent side="right" className="overflow-hidden p-0 sm:data-[side=right]:max-w-[820px]">
                    {open && (
                        <>
                            <SheetHeader className="gap-2 pr-14">
                                <div className="flex flex-wrap items-center gap-2.5">
                                    <SheetTitle>Run #{open.id}</SheetTitle>
                                    <DotLabel tone={RUN_TONE[open.status]} className="text-xs capitalize">
                                        {open.status}
                                    </DotLabel>
                                </div>
                                <SheetDescription className="flex flex-wrap items-center gap-x-4 gap-y-1">
                                    <span title={fullDate(open.started_at ?? open.created_at)}>
                                        {formatWhen(open.started_at ?? open.created_at)}
                                    </span>
                                    <span>{formatDuration(open.started_at, open.finished_at)}</span>
                                    <span className="capitalize">{open.trigger_kind.replace('_', ' ')} trigger</span>
                                </SheetDescription>
                                {open.steps.length > 0 && (
                                    <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
                                        {open.steps.map((step) => (
                                            <DotLabel key={step.node_id} tone={STEP_TONE[step.status]}>
                                                {nodeNames[step.node_id] ?? step.node_id}
                                            </DotLabel>
                                        ))}
                                    </div>
                                )}
                            </SheetHeader>
                            <LogViewer
                                key={open.id}
                                logs={output}
                                live={isRunActive(open.status)}
                                emptyText={isRunActive(open.status) ? 'Waiting for output...' : 'No output.'}
                                className="flex-1"
                            />
                        </>
                    )}
                </SheetContent>
            </Sheet>
        </>
    );
}
