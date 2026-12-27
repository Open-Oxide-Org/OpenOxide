export type StatusTone = 'ok' | 'busy' | 'off' | 'down' | 'bad';

export const TONE_DOT: Record<StatusTone, string> = {
    ok: 'bg-emerald-500',
    busy: 'animate-pulse bg-amber-500',
    off: 'bg-muted-foreground/50',
    /** Stopped on purpose: red like a failure, but nothing went wrong. */
    down: 'bg-rose-500',
    bad: 'bg-rose-500',
};

export function statusToneFor(raw?: string | null): StatusTone {
    const s = (raw || '').toUpperCase();
    if (['ERROR', 'FAILED', 'DEAD', 'UNHEALTHY'].includes(s)) return 'bad';
    if (
        [
            'BUILDING',
            'DEPLOYING',
            'STARTING',
            'RESTARTING',
            'PENDING',
            'QUEUED',
            'PREPARING',
            'STOPPING',
            'CANCELLING',
        ].includes(s)
    ) {
        return 'busy';
    }
    if (['RUNNING', 'ACTIVE', 'READY', 'HEALTHY', 'DEPLOYED'].includes(s)) return 'ok';
    if (['STOPPED', 'EXITED'].includes(s)) return 'down';
    return 'off';
}
