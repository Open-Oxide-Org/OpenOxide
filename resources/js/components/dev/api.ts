import { useEffect, useRef, useState } from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { errorMessage } from '../../lib/errorMessage';

export async function api<T>(url: string, init?: RequestInit): Promise<T> {
    const response = await fetch(url, {
        ...init,
        headers: { Accept: 'application/json', 'Content-Type': 'application/json', 'X-XSRF-TOKEN': csrfToken() },
        credentials: 'same-origin',
    });
    const data: unknown = await response.json().catch(() => null);
    if (!response.ok || data === null) {
        throw new Error(errorMessage(data) ?? `Request failed (${response.status}).`);
    }
    return data as T;
}

export const failureText = (failure: unknown) =>
    failure instanceof TypeError || !(failure instanceof Error) ? 'The panel could not be reached.' : failure.message;

/** Runs `poll` now and again `every` ms after it settles, only while the browser tab is visible. */
export function useVisiblePoll(poll: () => Promise<void>, every: number): () => void {
    const latest = useRef(poll);
    latest.current = poll;
    const [round, setRound] = useState(0);

    useEffect(() => {
        let timer: number | undefined;
        let stopped = false;
        let running = false;
        const run = async () => {
            window.clearTimeout(timer);
            if (stopped || running || document.visibilityState !== 'visible') return;
            running = true;
            // A failed round is shown by the poll itself; the next one tries again.
            await latest.current().catch(() => {});
            running = false;
            if (!stopped) timer = window.setTimeout(() => void run(), every);
        };
        const onVisibility = () => void run();
        document.addEventListener('visibilitychange', onVisibility);
        void run();
        return () => {
            stopped = true;
            window.clearTimeout(timer);
            document.removeEventListener('visibilitychange', onVisibility);
        };
    }, [every, round]);

    return () => setRound((value) => value + 1);
}
