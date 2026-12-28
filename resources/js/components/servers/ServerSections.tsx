import { useHttp } from '@inertiajs/react';
import { useCallback, useEffect, useState } from 'react';
import { useStaleFollowUp } from '../../hooks/useStaleFollowUp';
import { cn } from '../../lib/utils';

export interface ServerApplication {
    id: number;
    name: string;
    kind: 'app' | 'compose' | 'database';
    status: 'idle' | 'building' | 'running' | 'failed' | 'stopped';
    image: string | null;
    domain: string | null;
    project_id: number;
    project_name: string | null;
}

export const STATE_DOT: Record<string, string> = {
    running: 'bg-emerald-500',
    restarting: 'bg-amber-500',
    building: 'bg-amber-500',
    paused: 'bg-amber-500',
    failed: 'bg-rose-500',
    dead: 'bg-rose-500',
    exited: 'bg-rose-500',
    stopped: 'bg-rose-500',
    created: 'bg-muted-foreground/40',
    idle: 'bg-muted-foreground/40',
};

export function StateDot({ state, label }: { state: string; label?: string }) {
    return (
        <span className="inline-flex items-center gap-1.5 text-xs capitalize">
            <span className={cn('size-1.5 shrink-0 rounded-full', STATE_DOT[state] ?? 'bg-muted-foreground/40')} />
            {label ?? state}
        </span>
    );
}

export type Inspected<T> = ({ state: 'ready'; report: T } | { state: 'unavailable'; reason: string }) & {
    /** Set on a cached look that is being read again. */
    stale?: boolean;
};

/**
 * Loads an inspection once it is first shown; `reload` asks the host again. A `cached` one may be
 * answered from the panel's cache at first. `preload` loads it before it is shown, and `revalidate`
 * asks again in the background each time it is shown, keeping the last answer on screen meanwhile.
 */
export function useInspection<T>(
    url: string,
    active: boolean,
    { cached = false, preload = false, revalidate = false } = {},
) {
    const http = useHttp<Record<string, never>, Inspected<T>>({});
    const [result, setResult] = useState<Inspected<T> | null>(null);
    const [loading, setLoading] = useState(false);

    const load = useCallback(
        (from: string) => {
            setLoading(true);
            const fail = () => {
                setResult({
                    state: 'unavailable',
                    reason: 'The panel could not reach this server.',
                });
                setLoading(false);
            };
            void http
                .get(from, {
                    onSuccess: (response) => {
                        setResult(response);
                        setLoading(false);
                    },
                    onHttpException: fail,
                    onNetworkError: fail,
                })
                .catch(fail);
        },
        // eslint-disable-next-line react-hooks/exhaustive-deps
        [url],
    );
    const reload = useCallback(() => load(cached ? `${url}?refresh=1` : url), [load, url, cached]);
    useStaleFollowUp(result, loading, () => load(url));

    useEffect(() => {
        if (loading) return;
        if (result === null ? active || preload : active && revalidate) load(url);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [active, preload]);

    return { result, loading, reload };
}
