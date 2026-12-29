import { usePage, usePoll } from '@inertiajs/react';
import { echo, echoIsConfigured } from '@laravel/echo-react';
import { useContext, useEffect, useEffectEvent, useRef, useState } from 'react';
import { DashboardRealtimeConnected } from './useDashboardRealtime';
import { useLiveUpdates } from './useLiveUpdates';
import { useOlderLog } from './useOlderLog';
import { mergeTail, type OlderLog } from '../lib/logChunks';

const EVENT = '.deployment.log';
const POLL_MS = 500;
const encoder = new TextEncoder();
const byteLength = (text: string) => encoder.encode(text).length;

interface LogDelta {
    text: string;
    start: number;
    offset: number;
    done: boolean;
}

/** Polls the given props while `active` and live dashboard updates are off; returns whether they are on. */
export function useDeploymentFallbackPolling(active: boolean, only: string[]) {
    const connected = useContext(DashboardRealtimeConnected);
    const { start, stop } = usePoll(2000, { only }, { autoStart: false });

    useEffect(() => {
        if (active && !connected) start();
        return stop;
    }, [active, connected, start, stop]);

    return connected;
}

/**
 * A deployment's log, from its end, kept current while it runs. New text arrives as
 * `deployment.log` broadcasts, or as offset-based deltas fetched every 500 ms when live updates
 * are off, so the full deployment is never reloaded just to grow the log. A lost broadcast shows
 * as an offset gap and is fetched; a lost last one arrives with the props the finished deployment
 * reloads. Older lines are read as the reader scrolls back.
 */
export function useDeploymentLogs(
    deployment: { id: number; logs?: string | null; logs_start?: number },
    active: boolean,
    onFinished?: () => void,
): { text: string; older: OlderLog } {
    const live = useLiveUpdates();
    const userId = usePage<{ auth?: { user?: { id: number } } }>().props.auth?.user?.id;
    const initial = () => ({ text: deployment.logs ?? '', start: deployment.logs_start ?? 0 });
    const [log, setLog] = useState(initial);
    // Where the next text begins in the file.
    const bytes = useRef(log.start + byteLength(log.text));
    const fetching = useRef(false);
    const behind = useRef(false);
    const id = deployment.id;

    // The server copy wins once it is at least as far along (also after the final heading rewrite).
    const shownId = useRef(id);
    useEffect(() => {
        const server = initial();
        const end = server.start + byteLength(server.text);
        const switched = shownId.current !== id;
        shownId.current = id;
        if (switched || !active || end >= bytes.current) {
            bytes.current = end;
            setLog((held) => (switched ? server : mergeTail(held, server)));
        }
    }, [id, deployment.logs, deployment.logs_start, active]);

    const append = (chunk: string) => {
        if (!chunk) return;
        bytes.current += byteLength(chunk);
        setLog((current) => ({ ...current, text: current.text + chunk }));
    };

    const fetchDelta = useEffectEvent(async (resync = false) => {
        if (fetching.current) return;
        fetching.current = true;
        try {
            const query = resync ? '' : `?from=${bytes.current}`;
            const response = await fetch(`/deployments/${id}/logs${query}`, {
                headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
                credentials: 'same-origin',
            });
            if (!response.ok) return;
            const delta = (await response.json()) as LogDelta;
            if (resync) {
                bytes.current = delta.offset;
                setLog({ text: delta.text, start: delta.start });
            } else if (delta.start === bytes.current) {
                append(delta.text);
            } else if (delta.text !== '' || delta.offset !== bytes.current) {
                // The server text was rewritten (or ours drifted): start over from its copy.
                fetching.current = false;
                await fetchDelta(true);
            }
            if (delta.done) onFinished?.();
        } catch {
            // The next tick tries again.
        } finally {
            fetching.current = false;
        }
        if (behind.current) {
            behind.current = false;
            await fetchDelta();
        }
    });

    const onEvent = useEffectEvent((event: { deployment_id: number; offset: number; text: string }) => {
        if (event.deployment_id !== id) return;
        if (event.offset === bytes.current) append(event.text);
        else if (event.offset > bytes.current) {
            // A fetch already in flight may have been answered before this text existed.
            if (fetching.current) behind.current = true;
            else void fetchDelta();
        }
    });

    useEffect(() => {
        if (!active || userId == null || !echoIsConfigured()) return;
        const channel = echo<'reverb'>().private(`user.${userId}`);
        const listener = (event: { deployment_id: number; offset: number; text: string }) => onEvent(event);
        channel.listen(EVENT, listener);
        return () => {
            channel.stopListening(EVENT, listener);
        };
    }, [active, userId]);

    // Also runs when the connection drops or returns, which catches up on anything missed.
    useEffect(() => {
        if (!active) return;
        void fetchDelta();
        if (live) return;
        const timer = setInterval(() => void fetchDelta(), POLL_MS);
        return () => clearInterval(timer);
    }, [active, live, id]);

    const { head, older } = useOlderLog(`/deployments/${id}/logs`, log.start);
    return { text: head + log.text, older };
}
