import { type ReactNode, useState } from 'react';
import { durationTone, formatUs, type TraceSummary } from '../../lib/devInspector';
import { cn } from '../../lib/utils';
import { api, useVisiblePoll } from './api';
import { STATUS_TEXT } from './traceStatus';

interface Counts {
    running: number | null;
    failed: number | null;
    channels: number | null;
}

/** The state of the whole app on one line, beside the tabs. */
export function SummaryStrip({ traces }: { traces: TraceSummary[] }) {
    const [counts, setCounts] = useState<Counts>({ running: null, failed: null, channels: null });

    useVisiblePoll(async () => {
        const [queues, live] = await Promise.allSettled([
            api<{ depths: { reserved: number }[]; failed: unknown[] }>('/dev/inspector/queues'),
            api<{ channels: unknown[]; error: string | null }>('/dev/inspector/channels'),
        ]);
        const snapshot = queues.status === 'fulfilled' ? queues.value : null;
        setCounts({
            running: snapshot && snapshot.depths.reduce((sum, depth) => sum + depth.reserved, 0),
            failed: snapshot && snapshot.failed.length,
            channels: live.status === 'fulfilled' && !live.value.error ? live.value.channels.length : null,
        });
    }, 5000);

    const errors = traces.filter((trace) => trace.error).length;
    const requests = traces.filter((trace) => trace.kind === 'request' && trace.complete);
    const average = requests.length
        ? Math.round(requests.reduce((sum, trace) => sum + trace.durationUs, 0) / requests.length)
        : null;

    return (
        <dl className="grid w-full grid-cols-3 gap-y-2 text-xs sm:flex sm:w-auto sm:flex-wrap sm:items-center sm:pr-1">
            <Figure label="Traces">{traces.length}</Figure>
            <Figure label="Errors" className={cn(errors > 0 && STATUS_TEXT.danger)}>
                {errors}
            </Figure>
            <Figure label="Avg request" className={cn(average !== null && durationTone(average))}>
                {average === null ? '—' : formatUs(average)}
            </Figure>
            <Figure label="Running jobs">{counts.running ?? '—'}</Figure>
            <Figure label="Failed jobs" className={cn(!!counts.failed && STATUS_TEXT.danger)}>
                {counts.failed ?? '—'}
            </Figure>
            <Figure label="Live channels">{counts.channels ?? '—'}</Figure>
        </dl>
    );
}

function Figure({ label, className, children }: { label: string; className?: string; children: ReactNode }) {
    return (
        <div className="flex min-w-0 flex-col px-1 sm:flex-row sm:items-baseline sm:gap-1.5 sm:border-l sm:border-border/60 sm:px-2.5 sm:first:border-l-0 sm:first:pl-0 sm:last:pr-0">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className={cn('text-sm font-semibold text-foreground tabular-nums', className)}>{children}</dd>
        </div>
    );
}
