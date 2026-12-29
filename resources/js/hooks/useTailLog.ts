import { useEffect, useRef, useState } from 'react';
import { chunkUrl, fetchChunk, type OlderLog } from '../lib/logChunks';
import { useOlderLog } from './useOlderLog';

const POLL_MS = 1000;

/**
 * A run's log, read from its end and followed while `active`: only what was appended is fetched.
 * `signal` changing asks for it at once. Once the run is over its tail is read afresh.
 */
export function useTailLog(
    url: string | null,
    active: boolean,
    signal: unknown,
    fallback: { text: string; start: number } = { text: '', start: 0 },
): { text: string; older: OlderLog } {
    const [log, setLog] = useState<{ url: string; text: string; start: number; offset: number } | null>(null);
    const held = log?.url === url ? log : null;
    // Outlives a `signal`, so that only what is new is asked for.
    const read = useRef<{ url: string | null; offset: number | null }>({ url: null, offset: null });

    useEffect(() => {
        read.current = { url, offset: null };
    }, [url, active]);

    useEffect(() => {
        if (url === null) return;
        let current = true;
        let busy = false;
        const load = () => {
            if (busy) return;
            busy = true;
            const from = active ? read.current.offset : null;
            fetchChunk(chunkUrl(url, from === null ? {} : { from }))
                .then((chunk) => {
                    if (!current) return;
                    // The file was rewritten shorter: its tail is read next time.
                    const rewritten = from !== null && chunk.start !== from && chunk.text === '';
                    read.current.offset = rewritten ? null : chunk.offset;
                    if (rewritten) return;
                    setLog((previous) =>
                        previous?.url === url && chunk.start === from
                            ? { ...previous, text: previous.text + chunk.text, offset: chunk.offset }
                            : { url, ...chunk },
                    );
                })
                .catch(() => undefined)
                .finally(() => {
                    busy = false;
                });
        };
        load();
        const timer = active ? window.setInterval(load, POLL_MS) : undefined;
        return () => {
            current = false;
            window.clearInterval(timer);
        };
    }, [url, active, signal]);

    const shown = held ?? fallback;
    const { head, older } = useOlderLog(url, shown.start);
    return { text: head + shown.text, older };
}
