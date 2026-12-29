import { useEffect, useState } from 'react';
import { chunkUrl, type OlderLog } from '../../../../lib/logChunks';
import { useInspection } from '../../ServerSections';

const TAIL = 100;
const TAIL_STEP = 400;
const TAIL_MAX = 2000;

/** Docker's logs have no cursor, so older lines are had by asking for a longer tail. */
export function useTailedLogs<T>(url: string) {
    const [tail, setTail] = useState(TAIL);
    const inspection = useInspection<T>(chunkUrl(url, { tail }), true);
    const { reload, loading } = inspection;

    useEffect(() => {
        if (tail > TAIL) reload();
        // Only a longer tail asks again.
    }, [tail]);

    const older = (logs: string): OlderLog => ({
        // A read shorter than asked for is the whole log.
        has: tail < TAIL_MAX && (loading || logs.trimEnd().split('\n').length >= tail),
        loading,
        load: () => setTail((lines) => Math.min(lines + TAIL_STEP, TAIL_MAX)),
    });

    return { ...inspection, older };
}
