import type { TraceSummary } from '../../lib/devInspector';
import type { DotTone } from '../ui/dot-label';

/** A trace's one status: its HTTP code or job outcome where it has one. */
export function traceStatus(trace: TraceSummary): { tone: DotTone; label: string } {
    if (!trace.complete) return { tone: trace.error ? 'danger' : 'info', label: 'Running' };
    const label = trace.status ?? trace.outcome;
    return { tone: statusTone(label, trace.error), label: label ?? (trace.error ? 'Error' : 'OK') };
}

/** A client's mistake or a job put back warns; a server error or failed work is red. */
export function statusTone(status: string | null | undefined, error = false): DotTone {
    const code = Number(status);
    if ((code >= 400 && code < 500) || status === 'released') return 'warning';
    return error || code >= 500 || status === 'failed' || status === 'err' ? 'danger' : 'success';
}

export const STATUS_TEXT: Partial<Record<DotTone, string>> = {
    danger: 'text-rose-600 dark:text-rose-400',
    warning: 'text-amber-600 dark:text-amber-400',
};
