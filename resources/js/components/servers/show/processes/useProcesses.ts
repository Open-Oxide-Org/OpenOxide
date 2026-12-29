import { useHttp } from '@inertiajs/react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import type { ProcessTable } from './processes';

const REFRESH_MS = 2_000;
/** Just past the closest two readings the agent measures CPU between. */
const CPU_SETTLE_MS = 600;

/** A failure that another attempt will not fix until someone changes the server. */
export type Blocked = 'agent_required' | 'agent_update_required';

export interface ProcessFailure {
    blocked: Blocked | null;
    message: string;
}

function codeOf(body: unknown): unknown {
    try {
        return ((typeof body === 'string' ? JSON.parse(body) : body) as { code?: unknown } | null)?.code;
    } catch {
        return null;
    }
}

function failureOf(body: unknown): ProcessFailure {
    const code = codeOf(body);
    return {
        blocked: code === 'agent_required' || code === 'agent_update_required' ? code : null,
        message: errorMessage(body) ?? 'The processes could not be read.',
    };
}

/**
 * The server's process table, asked for again every two seconds while `live` and the document is
 * visible. Nothing runs once the caller unmounts.
 */
export function useProcesses(serverId: number, live: boolean) {
    const http = useHttp<Record<string, never>, ProcessTable>({});
    const [table, setTable] = useState<ProcessTable | null>(null);
    const [failure, setFailure] = useState<ProcessFailure | null>(null);
    const [loading, setLoading] = useState(false);
    const busy = useRef(false);
    const request = useRef(http);
    request.current = http;

    const load = useCallback(() => {
        if (busy.current) return;
        busy.current = true;
        setLoading(true);
        const finish = () => {
            busy.current = false;
            setLoading(false);
        };
        void request.current
            .get(`/servers/${serverId}/processes`, {
                onSuccess: (response) => {
                    setTable(response);
                    setFailure(null);
                },
                onHttpException: (response) => {
                    const next = failureOf(response.data);
                    if (next.blocked) setTable(null);
                    setFailure(next);
                },
                onNetworkError: () => setFailure({ blocked: null, message: 'The panel did not answer.' }),
            })
            .catch(() => undefined)
            .finally(finish);
    }, [serverId]);

    useEffect(() => () => request.current.cancel(), []);

    const polling = live && !failure?.blocked;
    useEffect(() => {
        if (!polling) return;
        let timer: number | undefined;
        const follow = () => {
            window.clearInterval(timer);
            if (document.visibilityState !== 'visible') return;
            load();
            timer = window.setInterval(load, REFRESH_MS);
        };
        follow();
        document.addEventListener('visibilitychange', follow);
        return () => {
            window.clearInterval(timer);
            document.removeEventListener('visibilitychange', follow);
        };
    }, [polling, load]);

    useEffect(() => {
        if (!polling || !table?.cpu_pending) return;
        const timer = window.setTimeout(load, CPU_SETTLE_MS);
        return () => window.clearTimeout(timer);
    }, [polling, table, load]);

    return { table, failure, loading, reload: load };
}
