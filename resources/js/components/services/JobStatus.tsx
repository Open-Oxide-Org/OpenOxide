import { DotLabel } from '../ui/dot-label';

const RUN_TONE: Record<string, 'success' | 'danger' | 'info' | 'warning'> = {
    succeeded: 'success',
    failed: 'danger',
    running: 'info',
    queued: 'warning',
};

/** Whether a schedule or backup rule is switched on. */
export function EnabledLabel({ enabled, className }: { enabled: boolean; className?: string }) {
    return (
        <DotLabel tone={enabled ? 'success' : 'muted'} className={className}>
            {enabled ? 'Active' : 'Paused'}
        </DotLabel>
    );
}

/** How the latest run of a schedule or backup rule ended; its output is the tooltip. */
export function LastRunLabel({ status, output }: { status: string; output?: string | null }) {
    return (
        <DotLabel
            tone={RUN_TONE[status] ?? 'muted'}
            pulse={status === 'running'}
            title={output ? `Last run: ${output}` : 'Last run'}
            className="capitalize"
        >
            {status}
        </DotLabel>
    );
}
