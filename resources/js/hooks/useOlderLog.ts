import { useCallback, useEffect, useRef, useState } from 'react';
import { chunkUrl, fetchChunk, type OlderLog } from '../lib/logChunks';
import { toast } from '../lib/toast';

/**
 * The part of a log before the tail a page holds. `start` is the file position that tail begins
 * at, and `url` answers `?before=`; a new url or start begins again.
 */
export function useOlderLog(url: string | null, start: number): { head: string; older: OlderLog } {
    const key = `${url}:${start}`;
    const [loaded, setLoaded] = useState({ key, text: '', from: start });
    const [loading, setLoading] = useState(false);
    const busy = useRef<string | null>(null);
    const current = loaded.key === key ? loaded : { key, text: '', from: start };
    const latest = useRef(current);
    latest.current = current;

    useEffect(() => {
        busy.current = null;
        setLoading(false);
    }, [key]);

    const load = useCallback(() => {
        const { from, key: asked } = latest.current;
        if (url === null || from <= 0 || busy.current === asked) return;
        busy.current = asked;
        setLoading(true);
        fetchChunk(chunkUrl(url, { before: from }))
            .then((chunk) => {
                if (latest.current.key !== asked) return;
                setLoaded({ key: asked, text: chunk.text + latest.current.text, from: chunk.start });
            })
            .catch(() => toast.error('Older lines could not be read.'))
            .finally(() => {
                if (busy.current !== asked) return;
                busy.current = null;
                setLoading(false);
            });
    }, [url]);

    const earlier = useCallback(async () => {
        let { from, text } = latest.current;
        while (url !== null && from > 0) {
            const chunk = await fetchChunk(chunkUrl(url, { before: from }));
            if (chunk.start >= from) break;
            text = chunk.text + text;
            from = chunk.start;
        }
        // What is already shown is added by the viewer.
        return text.slice(0, text.length - latest.current.text.length);
    }, [url]);

    return {
        head: current.text,
        older: { has: url !== null && current.from > 0, loading, load, earlier },
    };
}
