import { useEffect, useState } from 'react';
import { formatDuration, formatWhen, fullDate } from '../../lib/deployment-format';
import { DotLabel } from '../servers/swarmShared';
import { LogViewer } from '../services/LogViewer';
import { isRunActive, PORT_LABEL, type Port, type StepStatus, type WorkflowRun } from './types';

export const STEP_TONE = {
    pending: 'muted',
    running: 'info',
    waiting: 'warning',
    succeeded: 'success',
    failed: 'danger',
    skipped: 'muted',
} as const satisfies Record<StepStatus, string>;

const STEP_LABEL: Record<StepStatus, string> = {
    pending: 'Pending',
    running: 'Running',
    waiting: 'Waiting',
    succeeded: 'Succeeded',
    failed: 'Failed',
    skipped: 'Skipped',
};

/** The part of a run's log that belongs to one node: the branch it took and what it printed. */
export function nodeLog(output: string, nodeId: string): { port: Port | null; text: string } {
    const lines = output.split('\n');
    const at = lines.findIndex((line) => /^[✔✘–] /.test(line) && line.slice(2).startsWith(`${nodeId} `));
    if (at === -1) return { port: null, text: '' };
    const port = /→ (next|true|false|error)\s*$/.exec(lines[at])?.[1] as Port | undefined;
    const body: string[] = [];
    for (let i = at + 1; i < lines.length && lines[i].startsWith('  '); i++) body.push(lines[i].slice(2));
    return { port: port ?? null, text: body.join('\n') };
}

function useRunOutput(run: WorkflowRun | undefined) {
    const [output, setOutput] = useState('');
    const id = run?.id;
    const signature = run ? `${run.status}:${run.steps.map((step) => step.status).join()}` : '';

    useEffect(() => {
        if (id === undefined) return;
        let current = true;
        fetch(`/workflow-runs/${id}/log`, { headers: { Accept: 'application/json' }, cache: 'no-store' })
            .then((response) => (response.ok ? response.json() : null))
            .then((body: { output?: string } | null) => current && body && setOutput(body.output ?? ''))
            .catch(() => undefined);
        return () => {
            current = false;
        };
    }, [id, signature]);

    useEffect(() => setOutput(''), [id]);
    return output;
}

/** What this node did the last time the workflow ran: status, timing, branch taken and its output. */
export function NodeLastRun({ nodeId, run }: { nodeId: string; run: WorkflowRun | undefined }) {
    const output = useRunOutput(run);
    const step = run?.steps.find((candidate) => candidate.node_id === nodeId);

    if (!run) return <Empty>This workflow has not run yet. Press Run now to see what this step does.</Empty>;
    if (!step) return <Empty>This step was not part of the last run (run #{run.id}). It was added after it.</Empty>;

    const { port, text } = nodeLog(output, nodeId);
    const active = isRunActive(run.status) && (step.status === 'running' || step.status === 'waiting');

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-4">
            <dl className="grid grid-cols-2 gap-x-6 gap-y-3 text-[13px] sm:grid-cols-3">
                <Fact label="Result">
                    <DotLabel tone={STEP_TONE[step.status]} className="text-foreground">
                        {STEP_LABEL[step.status]}
                    </DotLabel>
                </Fact>
                <Fact label="Run">
                    <span title={fullDate(run.started_at ?? run.created_at)}>
                        #{run.id} · {formatWhen(run.started_at ?? run.created_at)}
                    </span>
                </Fact>
                <Fact label="Took">{formatDuration(step.started_at, step.finished_at)}</Fact>
                {step.exit_code !== null && <Fact label="Exit code">{step.exit_code}</Fact>}
                {port && <Fact label="Went to">{PORT_LABEL[port]}</Fact>}
            </dl>
            <LogViewer
                key={`${run.id}:${nodeId}`}
                logs={text}
                live={active}
                emptyText={
                    step.status === 'skipped'
                        ? 'Skipped: an earlier branch did not lead here.'
                        : active
                          ? 'Waiting for output...'
                          : 'This step printed nothing.'
                }
                className="min-h-64 flex-1"
            />
        </div>
    );
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
    return (
        <div className="flex min-w-0 flex-col gap-0.5">
            <dt className="text-[11px] font-medium tracking-wide text-muted-foreground uppercase">{label}</dt>
            <dd className="truncate text-foreground">{children}</dd>
        </div>
    );
}

function Empty({ children }: { children: React.ReactNode }) {
    return (
        <p className="rounded-lg border border-dashed border-border px-4 py-8 text-center text-[13px] text-muted-foreground">
            {children}
        </p>
    );
}
