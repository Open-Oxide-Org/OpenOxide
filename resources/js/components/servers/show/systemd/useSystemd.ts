import { useCallback, useEffect, useState } from 'react';
import { csrfToken } from '../../../../lib/csrfToken';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';
import type { Unit, UnitAction } from './systemd';

export const unitUrl = (serverId: number, name: string) =>
    `/servers/${serverId}/systemd/units/${encodeURIComponent(name)}`;

export async function getJson<T>(url: string, signal?: AbortSignal): Promise<T> {
    const response = await fetch(url, { headers: { Accept: 'application/json' }, signal });
    if (!response.ok) throw new Error(errorMessage(await response.text()) ?? 'The server could not be read.');
    return (await response.json()) as T;
}

type Inspected<T> = { state: 'ready'; report: T } | { state: 'unavailable'; reason: string };

export interface Reading<T> {
    report: T | null;
    reason: string | null;
    loading: boolean;
    reload: () => void;
}

/** One reading per visit or refresh; the last report stays on screen while the next is fetched. */
export function useReading<T>(url: string, enabled: boolean): Reading<T> {
    const [report, setReport] = useState<T | null>(null);
    const [reason, setReason] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);
    const [round, setRound] = useState(0);

    useEffect(() => {
        if (!enabled) return;
        const abort = new AbortController();
        setLoading(true);
        getJson<Inspected<T>>(url, abort.signal)
            .then((result) => {
                setReport(result.state === 'ready' ? result.report : null);
                setReason(result.state === 'ready' ? null : result.reason);
                setLoading(false);
            })
            .catch((failure: Error) => {
                if (abort.signal.aborted) return;
                setReason(failure.message);
                setLoading(false);
            });
        return () => abort.abort();
    }, [url, enabled, round]);

    const reload = useCallback(() => setRound((value) => value + 1), []);
    return { report, reason, loading, reload };
}

/**
 * A listing in two steps: names and states at once, then everything else. `brief` is true while only
 * the first has arrived.
 */
export function useUnitReading<T>(url: string, enabled: boolean): Reading<T> & { brief: boolean } {
    const full = useReading<T>(url, enabled);
    const first = useReading<T>(`${url}?detail=brief`, enabled && !full.report);
    const brief = !full.report && first.report !== null;
    return { ...full, report: full.report ?? first.report, brief };
}

const DONE: Record<UnitAction, string> = {
    start: 'Started',
    stop: 'Stopped',
    restart: 'Restarted',
    reload: 'Reloaded',
    enable: 'Enabled',
    disable: 'Disabled',
};

export function useUnitAction(serverId: number, onSettled: () => void) {
    const [running, setRunning] = useState<string | null>(null);

    const run = async (unit: Unit, action: UnitAction, acknowledged = false) => {
        setRunning(unit.name);
        try {
            const response = await fetch(`${unitUrl(serverId, unit.name)}/actions`, {
                method: 'POST',
                headers: {
                    Accept: 'application/json',
                    'Content-Type': 'application/json',
                    'X-XSRF-TOKEN': csrfToken(),
                },
                body: JSON.stringify({ action, acknowledged }),
            }).catch(() => {
                throw new Error('The panel did not answer. Refresh to see what changed.');
            });
            if (!response.ok) throw new Error(errorMessage(await response.text()) ?? 'The action failed.');
            toast.success(`${DONE[action]} ${unit.name}.`);
        } catch (failure) {
            toast.error((failure as Error).message);
        }
        setRunning(null);
        onSettled();
    };

    return { run, running };
}
