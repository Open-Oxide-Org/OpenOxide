import { useHttp } from '@inertiajs/react';
import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import { followLogStream } from '../../../../lib/logStream';

/** What following keeps; older lines fall off the top. */
const KEPT = 2_000;

export interface HostLogEntry {
    cursor: string;
    time_us: number;
    priority: number | null;
    identifier: string | null;
    unit: string | null;
    pid: number | null;
    message: string;
}

interface HostLogs {
    entries: HostLogEntry[];
    cursor: string | null;
    has_older: boolean;
    volatile: boolean;
}

/**
 * The entries matching `params` (no read while `null`). While `follow` and the document is visible,
 * the host's journal is followed and what was written since the last entry is read when it says so.
 */
export function useHostLogs(
    serverId: number,
    params: string | null,
    follow: boolean,
    /** The host ended the follow, or could not start one. */
    onStopped?: () => void,
) {
    const http = useHttp<Record<string, never>, HostLogs>({});
    const request = useRef(http);
    request.current = http;
    // Its own request, so reading back never cancels a follow.
    const olderHttp = useHttp<Record<string, never>, HostLogs>({});
    const olderRequest = useRef(olderHttp);
    olderRequest.current = olderHttp;
    const [loadingOlder, setLoadingOlder] = useState(false);
    const olderBusy = useRef(false);
    const [logs, setLogs] = useState<HostLogs | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);
    const cursor = useRef<string | null>(null);
    const busy = useRef(false);
    // News that arrived during a read, which may not have included it.
    const stale = useRef(false);
    // Answers for filters that are no longer shown are dropped.
    const generation = useRef(0);

    const load = useCallback(
        function read(after: string | null) {
            if (params === null) return;
            if (busy.current) {
                stale.current = true;
                return;
            }
            busy.current = true;
            const asked = generation.current;
            const current = () => asked === generation.current;
            if (!after) setLoading(true);
            const query = new URLSearchParams(params);
            if (after) query.set('after', after);
            const fail = (message: string) => {
                if (current()) setError(message);
            };
            void request.current
                .get(`/servers/${serverId}/logs?${query}`, {
                    onSuccess: (response) => {
                        if (!current()) return;
                        setError(null);
                        cursor.current = response.cursor ?? after;
                        if (!after) setLogs(response);
                        else if (response.entries.length > 0) {
                            setLogs((previous) => {
                                const shown = previous?.entries ?? [];
                                // What was read back on purpose is not dropped by following.
                                const kept = Math.max(KEPT, shown.length);
                                const all = [...shown, ...response.entries];
                                return {
                                    ...response,
                                    entries: all.slice(-kept),
                                    has_older: all.length > kept || (previous?.has_older ?? false),
                                };
                            });
                        }
                    },
                    onHttpException: (response) => fail(errorMessage(response.data) ?? 'The logs could not be read.'),
                    onNetworkError: () => fail('The panel did not answer.'),
                })
                .catch(() => undefined)
                .finally(() => {
                    if (!current()) return;
                    busy.current = false;
                    setLoading(false);
                    if (!stale.current) return;
                    stale.current = false;
                    read(cursor.current);
                });
        },
        [serverId, params],
    );

    const reload = useCallback(() => load(null), [load]);

    const oldest = logs?.entries[0]?.cursor;
    const loadOlder = useCallback(() => {
        if (params === null || !oldest || olderBusy.current) return;
        olderBusy.current = true;
        setLoadingOlder(true);
        const asked = generation.current;
        const current = () => asked === generation.current;
        const query = new URLSearchParams(params);
        query.set('before', oldest);
        const fail = (message: string) => {
            if (current()) setError(message);
        };
        void olderRequest.current
            .get(`/servers/${serverId}/logs?${query}`, {
                onSuccess: (response) => {
                    if (!current()) return;
                    setError(null);
                    setLogs(
                        (previous) =>
                            previous && {
                                ...previous,
                                entries: [...response.entries, ...previous.entries],
                                has_older: response.has_older,
                            },
                    );
                },
                onHttpException: (response) => fail(errorMessage(response.data) ?? 'The logs could not be read.'),
                onNetworkError: () => fail('The panel did not answer.'),
            })
            .catch(() => undefined)
            .finally(() => {
                if (!current()) return;
                olderBusy.current = false;
                setLoadingOlder(false);
            });
    }, [serverId, params, oldest]);

    useEffect(() => {
        cursor.current = null;
        setLogs(null);
        setError(null);
        load(null);
        return () => {
            generation.current += 1;
            busy.current = false;
            stale.current = false;
            olderBusy.current = false;
            setLoading(false);
            setLoadingOlder(false);
            request.current.cancel();
            olderRequest.current.cancel();
        };
    }, [load]);

    const ended = useEffectEvent(() => onStopped?.());
    useEffect(() => {
        if (!follow || params === null) return;
        return followLogStream(
            `/servers/${serverId}/logs/stream?${params}`,
            () => load(cursor.current),
            undefined,
            undefined,
            () => ended(),
        );
    }, [follow, serverId, params, load]);

    const older = { has: logs?.has_older ?? false, loading: loadingOlder, load: loadOlder };

    return { logs, error, loading, reload, older };
}
