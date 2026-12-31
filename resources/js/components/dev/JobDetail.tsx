import { Link } from '@inertiajs/react';
import { Database, RotateCcw, Trash2, X } from 'lucide-react';
import type { ReactNode } from 'react';
import { formatBytes, type Span } from '../../lib/devInspector';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import type { AgentServer } from './AgentsTab';
import { QueueLabel } from './QueueLabel';
import { age, fullTime, type Job, JOB_STATES, jobState, serverId } from './queueJobs';
import { ServerLabel } from './ServerLabel';
import { Section, SpanTable } from './SpanTable';
import { CodeBlock, copy, CopyButton } from './TraceDetail';
import { STATUS_TEXT } from './traceStatus';

/** One job: what it was given, why it failed as far as the server tells, and its recorded attempts. */
export function JobDetail({
    job,
    path,
    runs,
    listed,
    servers,
    onOpenTrace,
    onRetry,
    onDelete,
    onClose,
}: {
    job: Job;
    /** Its full type path, once a run of it has been seen. */
    path?: string;
    /** Its attempts still held in memory. */
    runs: Span[];
    /** False once the job has left the list it was opened from. */
    listed: boolean;
    servers: AgentServer[];
    onOpenTrace: (traceId: string) => void;
    onRetry: () => void;
    onDelete: () => void;
    onClose: () => void;
}) {
    const failed = job.errorBytes !== null;
    const state = JOB_STATES[jobState(job)];
    const server = serverId(job.data);
    const attempts = job.attempts ?? runs.at(-1)?.attributes.attempt;

    return (
        <div className="flex h-full min-h-0 min-w-0 flex-col">
            <header className="flex shrink-0 items-start gap-3 border-b border-border/60 py-3 pr-2.5 pl-4 sm:pl-5">
                <div className="min-w-0 flex-1">
                    <h3 className="truncate text-sm/6 font-semibold text-foreground" title={path ?? job.job}>
                        {job.job}
                    </h3>
                    <p className="flex flex-wrap items-center gap-x-3 text-xs/5 text-muted-foreground tabular-nums">
                        {listed ? (
                            <DotLabel
                                tone={state.tone}
                                pulse={job.running}
                                title={state.hint}
                                className={STATUS_TEXT[state.tone]}
                            >
                                {state.label}
                            </DotLabel>
                        ) : (
                            <DotLabel tone="muted">No longer listed</DotLabel>
                        )}
                        <span title={fullTime(job.at)}>
                            {failed ? 'Failed' : 'Queued'} {age(job.at)}
                        </span>
                    </p>
                </div>
                <div className="flex shrink-0 gap-0.5 text-muted-foreground">
                    {failed && (
                        <>
                            <HeaderAction label="Retry" disabled={!listed} onClick={onRetry}>
                                <RotateCcw />
                            </HeaderAction>
                            <HeaderAction
                                label="Delete"
                                disabled={!listed}
                                className="hover:bg-danger-bg hover:text-danger"
                                onClick={onDelete}
                            >
                                <Trash2 />
                            </HeaderAction>
                        </>
                    )}
                    <HeaderAction label="Close" onClick={onClose}>
                        <X />
                    </HeaderAction>
                </div>
            </header>
            <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto overscroll-contain px-4 py-5 sm:px-5">
                {job.errorBytes !== null && (
                    <Section title="Error">
                        <div className="flex items-center gap-3 rounded-lg border border-border bg-background py-2 pr-1.5 pl-3 text-xs/5">
                            <p className="min-w-0 flex-1 text-muted-foreground">
                                <span className="font-medium text-foreground">
                                    {formatBytes(job.errorBytes)} message.
                                </span>{' '}
                                Its text can quote secrets, so the inspector does not show it. Read it in the{' '}
                                <code className="font-mono text-foreground">failed_jobs</code> table.
                            </p>
                            <Button
                                variant="ghost"
                                size="icon"
                                className="size-8 shrink-0 text-muted-foreground"
                                aria-label="Open failed_jobs in SQLite Studio"
                                title="Open failed_jobs in SQLite Studio"
                                nativeButton={false}
                                render={<Link href="/dev/db#failed_jobs" />}
                            >
                                <Database />
                            </Button>
                        </div>
                    </Section>
                )}

                <Section title="Payload" note="Text is shown by its size only">
                    {job.data === null ? (
                        <p className="rounded-lg border border-border bg-background px-3 py-2.5 text-xs/5 text-muted-foreground">
                            This job takes no data.
                        </p>
                    ) : (
                        <div className="overflow-hidden rounded-lg border border-border bg-background text-xs/5">
                            <CodeBlock name="data" value={JSON.stringify(job.data)} />
                        </div>
                    )}
                </Section>

                <Section title="Details">
                    <dl className="divide-y divide-border/60 rounded-lg border border-border bg-background text-xs/5">
                        <Detail label="Class" copied={path ?? job.job}>
                            <span className="font-mono">{path ?? job.job}</span>
                        </Detail>
                        <Detail label="Job ID" copied={job.id}>
                            <span className="font-mono">{job.id}</span>
                        </Detail>
                        <Detail label="Queue">
                            <QueueLabel queue={job.queue} />
                        </Detail>
                        {server !== null && (
                            <Detail label="Server">
                                <ServerLabel servers={servers} id={server} />
                            </Detail>
                        )}
                        {attempts !== undefined && <Detail label="Attempts">{attempts}</Detail>}
                        <Detail label={failed ? 'Failed at' : 'Queued at'}>{fullTime(job.at)}</Detail>
                    </dl>
                </Section>

                {failed && (
                    <Section title="Recorded attempts" count={runs.length}>
                        <SpanTable
                            spans={runs}
                            label={{
                                title: 'Attempt',
                                minWidth: 100,
                                cell: (run) => `#${run.attributes.attempt ?? '?'}`,
                            }}
                            columns={[
                                {
                                    title: 'Outcome',
                                    width: 110,
                                    cell: (run) => run.attributes['openoxide.job.outcome'] ?? '—',
                                },
                            ]}
                            empty="No attempt is still held in memory"
                            onOpen={onOpenTrace}
                        />
                    </Section>
                )}
            </div>
        </div>
    );
}

function HeaderAction({
    label,
    className,
    disabled,
    onClick,
    children,
}: {
    label: string;
    className?: string;
    disabled?: boolean;
    onClick: () => void;
    children: ReactNode;
}) {
    return (
        <Button
            variant="ghost"
            size="icon"
            className={cn('size-8', className)}
            aria-label={label}
            title={label}
            disabled={disabled}
            onClick={onClick}
        >
            {children}
        </Button>
    );
}

function Detail({ label, copied, children }: { label: string; copied?: string; children: ReactNode }) {
    return (
        <div className="grid min-h-9 grid-cols-[5.5rem_minmax(0,1fr)_2rem] items-center gap-x-3 pr-1 pl-3 tabular-nums sm:grid-cols-[8rem_minmax(0,1fr)_2rem]">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="min-w-0 py-1 [overflow-wrap:anywhere]">{children}</dd>
            {copied && <CopyButton label={`Copy ${label}`} onClick={() => void copy(copied, label)} />}
        </div>
    );
}
