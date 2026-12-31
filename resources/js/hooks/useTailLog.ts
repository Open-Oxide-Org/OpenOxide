import { useEffect, useRef, useState } from 'react';
import { chunkUrl, fetchChunk, type OlderLog } from '../lib/logChunks';
import { coalesced, followLogStream } from '../lib/logStream';
import { useOlderLog } from './useOlderLog';

/**
 * A run's log, read from its end and followed while `active`: the server says when its file grows
 * and only what was appended is fetched. `signal` changing asks for it at once. Once the run is
 * over its tail is read afresh.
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
    const reread = useRef<() => void>(undefined);

    useEffect(() => {
        read.current = { url, offset: null };
    }, [url, active]);

    useEffect(() => {
        if (url === null) return;
        let current = true;
        const load = coalesced(async () => {
            if (!current) return;
            const from = active ? read.current.offset : null;
            await fetchChunk(chunkUrl(url, from === null ? {} : { from }))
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
                .catch(() => undefined);
        });
        reread.current = load;
        load();
        const stop = active ? followLogStream(`${url}/stream`, load) : undefined;
        return () => {
            current = false;
            stop?.();
        };
    }, [url, active]);

    useEffect(() => reread.current?.(), [signal]);

    const shown = held ?? fallback;
    const { head, older } = useOlderLog(url, shown.start);
    return { text: head + shown.text, older };
}
