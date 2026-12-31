import { Activity, Layers, RotateCcw, Trash2 } from 'lucide-react';
import { useRef, useState } from 'react';
import { formatBytes, jobPaths, jobRuns, type Span, splitJobPath } from '../../lib/devInspector';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { ClearFilters, ConfirmDialog, FilterMenu, Toolbar, ToolbarSearch } from '../ListKit';
import { allOption, dotOption } from '../shared/OptionIcons';
import { Button } from '../ui/button';
import { DotLabel, type DotTone } from '../ui/dot-label';
import { Sheet, SheetContent, SheetTitle } from '../ui/sheet';
import { TabBar } from '../ui/tab-bar';
import { DataTable, RowAction, RowActions, Td, Tr } from '../ui/table';
import { type AgentServer, useAgentServers } from './AgentsTab';
import { api, failureText, useVisiblePoll } from './api';
import { JobDetail } from './JobDetail';
import { QueueLabel } from './QueueLabel';
import {
    age,
    type Depth,
    fullTime,
    type Job,
    JOB_STATES,
    type JobState,
    jobState,
    queueLook,
    serverId,
    type Snapshot,
} from './queueJobs';
import { ServerLabel } from './ServerLabel';
import { Col, Empty } from './SpanTable';
import { STATUS_TEXT } from './traceStatus';

type Confirming = { action: 'retry' | 'forget'; job: Job } | { action: 'clear' };
type List = 'active' | 'failed';

const stateOption = (state: JobState) => dotOption(state, JOB_STATES[state].label, JOB_STATES[state].tone);
const STATES = [
    allOption('all', 'Any status', Activity),
    stateOption('pending'),
    stateOption('running'),
    stateOption('retrying'),
];
type StateFilter = 'all' | JobState;

const DIALOGS = {
    retry: {
        title: (name: string) => `Retry ${name}?`,
        description: 'The job runs again with whatever it was given, so a deployment would deploy again.',
        confirmLabel: 'Retry',
        tone: 'default',
    },
    forget: {
        title: (name: string) => `Delete ${name}?`,
        description: 'The failed job cannot be retried afterwards.',
        confirmLabel: 'Delete',
        tone: 'destructive',
    },
    clear: {
        title: () => 'Delete waiting test jobs?',
        description: 'Only the inspector’s own probe jobs that no worker has taken.',
        confirmLabel: 'Delete',
        tone: 'destructive',
    },
} as const;

export function QueuesTab({
    runs,
    onOpen,
}: {
    /** The job runs recorded by the trace feed. */
    runs: Span[];
    onOpen: (traceId: string) => void;
}) {
    const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [confirming, setConfirming] = useState<Confirming | null>(null);
    const [list, setList] = useState<List>('active');
    const [search, setSearch] = useState('');
    const [queue, setQueue] = useState('all');
    const [state, setState] = useState<StateFilter>('all');
    const [selected, setSelected] = useState<Job | null>(null);
    const drawer = useRef<HTMLDivElement>(null);
    // The job as last seen: it may finish while open, and the drawer still shows it sliding out.
    const last = useRef<Job | null>(null);
    const servers = useAgentServers(5000);

    const refresh = useVisiblePoll(async () => {
        try {
            setSnapshot(await api<Snapshot>('/dev/inspector/queues'));
            setError(null);
        } catch (failure) {
            setError(failureText(failure));
        }
    }, 2000);

    const run = async (request: Confirming) => {
        try {
            if (request.action === 'retry') {
                await api('/dev/inspector/queues/retries', {
                    method: 'POST',
                    body: JSON.stringify({ id: request.job.id }),
                });
                toast.success('Job pushed back onto its queue.');
                setSelected(null);
            } else if (request.action === 'forget') {
                await api(`/dev/inspector/queues/failed/${request.job.id}`, { method: 'DELETE' });
                toast.success('Failed job deleted.');
                setSelected(null);
            } else {
                const { deleted } = await api<{ deleted: number }>('/dev/inspector/queues/tests', { method: 'DELETE' });
                toast.success(`Test jobs deleted: ${deleted}`);
            }
        } catch (failure) {
            toast.error(failureText(failure));
        }
        refresh();
    };

    const active = snapshot?.jobs ?? [];
    const failed = snapshot?.failed ?? [];
    const jobs = list === 'active' ? active : failed;
    const paths = jobPaths(runs);

    const current = selected && [...active, ...failed].find((job) => job.id === selected.id);
    if (selected) last.current = current ?? (last.current?.id === selected.id ? last.current : selected);
    const open = last.current;
    const openRuns = open ? jobRuns(runs, open.id) : [];
    const pathOf = (job: Job) => paths.get(job.job);

    const depths = snapshot?.depths ?? [];
    // A failed job may be from a queue that has since gone.
    const queues = [...new Set([...depths.map((depth) => depth.queue), ...failed.map((job) => job.queue)])].sort();
    const queueOptions = [
        allOption<string>('all', 'All queues', Layers),
        ...queues.map((name) => {
            const { icon: Icon, color } = queueLook(name);
            return { value: name, label: name, icon: <Icon className={color} /> };
        }),
    ];

    const filtered = search.trim() !== '' || queue !== 'all' || (list === 'active' && state !== 'all');
    const shown = jobs.filter((job) => {
        if (queue !== 'all' && job.queue !== queue) return false;
        if (list === 'active' && state !== 'all' && jobState(job) !== state) return false;
        return `${pathOf(job) ?? job.job} ${job.id}`.toLowerCase().includes(search.trim().toLowerCase());
    });
    const dialog = DIALOGS[confirming?.action ?? 'clear'];

    return (
        <div className="flex shrink-0 flex-col gap-5">
            {error && (
                <DotLabel tone="danger" className="text-[13px]">
                    {error}
                </DotLabel>
            )}
            {queues.length > 0 && (
                <QueueTable
                    rows={queues.map((name) => ({
                        ...(depths.find((depth) => depth.queue === name) ?? {
                            queue: name,
                            pending: 0,
                            delayed: 0,
                            reserved: 0,
                        }),
                        failed: failed.filter((job) => job.queue === name).length,
                    }))}
                    selected={queue}
                    onSelect={(name) => setQueue(name === queue ? 'all' : name)}
                />
            )}

            <div className="flex shrink-0 flex-col gap-3">
                <Toolbar>
                    <TabBar
                        size="sm"
                        tabs={[
                            { id: 'active', label: 'Active', count: active.length },
                            { id: 'failed', label: 'Failed', count: failed.length },
                        ]}
                        current={list}
                        onSelect={setList}
                    />
                    <ToolbarSearch value={search} onChange={setSearch} placeholder="Search jobs…" />
                    <FilterMenu searchable title="Queue" value={queue} options={queueOptions} onChange={setQueue} />
                    {list === 'active' && (
                        <FilterMenu title="Status" value={state} options={STATES} onChange={setState} />
                    )}
                    {list === 'active' && (
                        <Button
                            variant="outline"
                            size="icon"
                            className="size-8"
                            aria-label="Delete waiting test jobs"
                            title="Delete waiting test jobs"
                            disabled={!active.some((job) => job.test && !job.running)}
                            onClick={() => setConfirming({ action: 'clear' })}
                        >
                            <Trash2 />
                        </Button>
                    )}
                    {filtered && (
                        <ClearFilters
                            onClick={() => {
                                setSearch('');
                                setQueue('all');
                                setState('all');
                            }}
                        />
                    )}
                </Toolbar>
                {shown.length === 0 ? (
                    <Empty
                        title={
                            !snapshot
                                ? 'Loading…'
                                : filtered
                                  ? 'No job matches the filters'
                                  : list === 'active'
                                    ? 'Nothing is queued'
                                    : 'No failed jobs'
                        }
                    />
                ) : (
                    <JobTable
                        key={list}
                        list={list}
                        jobs={shown}
                        pathOf={pathOf}
                        servers={servers}
                        selected={selected?.id}
                        onSelect={setSelected}
                        onAsk={(action, job) => setConfirming({ action, job })}
                    />
                )}
            </div>

            <Sheet open={selected !== null} onOpenChange={(next) => !next && setSelected(null)}>
                <SheetContent
                    showCloseButton={false}
                    // The panel itself: focusing its first button would pop that button's tooltip.
                    ref={drawer}
                    initialFocus={drawer}
                    className="outline-none sm:data-[side=right]:max-w-[min(44rem,calc(100%-1.5rem))]"
                >
                    <SheetTitle className="sr-only">Job</SheetTitle>
                    {open && (
                        <JobDetail
                            key={open.id}
                            job={open}
                            path={openRuns[0]?.attributes.job ?? pathOf(open)}
                            runs={openRuns}
                            listed={current !== undefined}
                            servers={servers}
                            onOpenTrace={onOpen}
                            onRetry={() => setConfirming({ action: 'retry', job: open })}
                            onDelete={() => setConfirming({ action: 'forget', job: open })}
                            onClose={() => setSelected(null)}
                        />
                    )}
                </SheetContent>
            </Sheet>

            <ConfirmDialog
                open={confirming !== null}
                onClose={() => setConfirming(null)}
                onConfirm={() => confirming && void run(confirming)}
                title={dialog.title(confirming && 'job' in confirming ? confirming.job.job : '')}
                description={dialog.description}
                confirmLabel={dialog.confirmLabel}
                tone={dialog.tone}
            />
        </div>
    );
}

/** Narrow on a phone, so the queue's name has room. */
const COUNT_COLUMN = 'max-sm:w-17 max-sm:pr-1.5';

type QueueRow = Depth & { failed: number };

/** Each queue's load; clicking one filters the jobs below to it. */
function QueueTable({
    rows,
    selected,
    onSelect,
}: {
    rows: QueueRow[];
    selected: string;
    onSelect: (queue: string) => void;
}) {
    return (
        <div className="flex shrink-0 flex-col">
            <DataTable
                storageKey="dev-queues"
                minWidth={320}
                head={
                    <>
                        <Col first>Queue</Col>
                        <Col className={COUNT_COLUMN}>Pending</Col>
                        <Col className="max-sm:hidden">Delayed</Col>
                        <Col className={COUNT_COLUMN}>Running</Col>
                        <Col className={COUNT_COLUMN}>Failed</Col>
                    </>
                }
            >
                {rows.map((row) => (
                    <Tr key={row.queue} selected={selected === row.queue} onClick={() => onSelect(row.queue)}>
                        <Td first height={40}>
                            {/* The keyboard's way in: its click reaches the row. */}
                            <button
                                type="button"
                                aria-pressed={selected === row.queue}
                                title={selected === row.queue ? 'Show every queue' : `Show only the ${row.queue} queue`}
                                className="flex max-w-full cursor-pointer rounded-sm font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                                <QueueLabel queue={row.queue} />
                            </button>
                        </Td>
                        <Td height={40}>
                            <Count value={row.pending} tone="muted" />
                        </Td>
                        <Td height={40} className="max-sm:hidden">
                            <Count value={row.delayed} tone="warning" />
                        </Td>
                        <Td height={40}>
                            <Count value={row.reserved} tone="info" pulse />
                        </Td>
                        <Td height={40}>
                            <Count value={row.failed} tone="danger" className={STATUS_TEXT.danger} />
                        </Td>
                    </Tr>
                ))}
            </DataTable>
        </div>
    );
}

/** A count with its status dot; a zero is quiet. */
function Count({
    value,
    tone,
    pulse,
    className,
}: {
    value: number;
    tone: DotTone;
    pulse?: boolean;
    className?: string;
}) {
    if (value === 0) return <span className="text-muted-foreground/60">0</span>;
    return (
        <DotLabel tone={tone} pulse={pulse} className={cn('font-medium', className)}>
            {value}
        </DotLabel>
    );
}

function JobTable({
    list,
    jobs,
    pathOf,
    servers,
    selected,
    onSelect,
    onAsk,
}: {
    list: List;
    jobs: Job[];
    pathOf: (job: Job) => string | undefined;
    servers: AgentServer[];
    selected?: string;
    onSelect: (job: Job) => void;
    onAsk: (action: 'retry' | 'forget', job: Job) => void;
}) {
    const failed = list === 'failed';
    return (
        <div className="flex shrink-0 flex-col">
            <DataTable
                storageKey={`dev-jobs-${list}`}
                minWidth={failed ? 960 : 880}
                className="lg:max-h-[max(26rem,calc(100dvh-29rem))]"
                head={
                    <>
                        <Col first>Job</Col>
                        <Col width={130}>Queue</Col>
                        <Col width={220}>Server</Col>
                        <Col width={110}>Status</Col>
                        <Col width={90}>{failed ? 'Error' : 'Attempts'}</Col>
                        <Col width={110}>{failed ? 'Failed' : 'Queued'}</Col>
                        {failed && <Col width={90}>Actions</Col>}
                    </>
                }
            >
                {jobs.map((job) => {
                    const server = serverId(job.data);
                    const state = JOB_STATES[jobState(job)];
                    const path = pathOf(job);
                    return (
                        <Tr key={job.id} selected={selected === job.id} onClick={() => onSelect(job)}>
                            <Td first height={40}>
                                {/* The keyboard's way in: its click reaches the row. */}
                                <button
                                    type="button"
                                    aria-haspopup="dialog"
                                    title={path ?? job.job}
                                    className="flex max-w-full cursor-pointer items-baseline gap-2 rounded-sm text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                                >
                                    <span className="max-w-full shrink-0 truncate font-medium">{job.job}</span>
                                    {path && (
                                        <span className="truncate font-mono text-[11px] text-muted-foreground">
                                            {splitJobPath(path).module}
                                        </span>
                                    )}
                                </button>
                            </Td>
                            <Td height={40} muted>
                                <QueueLabel queue={job.queue} />
                            </Td>
                            <Td height={40} muted>
                                {server === null ? '—' : <ServerLabel servers={servers} id={server} />}
                            </Td>
                            <Td height={40}>
                                <DotLabel
                                    tone={state.tone}
                                    pulse={job.running}
                                    title={state.hint}
                                    className={STATUS_TEXT[state.tone]}
                                >
                                    {state.label}
                                </DotLabel>
                            </Td>
                            <Td height={40} muted>
                                {job.errorBytes === null ? (
                                    job.attempts
                                ) : (
                                    <span title="The message’s size: its text can quote secrets, so it is not shown here">
                                        {formatBytes(job.errorBytes)}
                                    </span>
                                )}
                            </Td>
                            <Td height={40} muted>
                                <span title={fullTime(job.at)}>{age(job.at)}</span>
                            </Td>
                            {failed && (
                                <Td height={40} className="py-0!">
                                    <RowActions>
                                        <RowAction
                                            label="Retry"
                                            aria-label={`Retry ${job.job}`}
                                            onClick={() => onAsk('retry', job)}
                                        >
                                            <RotateCcw className="size-4" />
                                        </RowAction>
                                        <RowAction
                                            danger
                                            label="Delete"
                                            aria-label={`Delete ${job.job}`}
                                            onClick={() => onAsk('forget', job)}
                                        >
                                            <Trash2 className="size-4" />
                                        </RowAction>
                                    </RowActions>
                                </Td>
                            )}
                        </Tr>
                    );
                })}
            </DataTable>
        </div>
    );
}
