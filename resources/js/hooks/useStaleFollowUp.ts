import { useEffect, useRef } from 'react';

const FOLLOW_UP_MS = 3000;
const MAX_FOLLOW_UPS = 3;

/** Asks again after a stale answer, which the panel is already replacing behind it. */
export function useStaleFollowUp(answer: { stale?: boolean } | null, busy: boolean, ask: () => void) {
    const asked = useRef(0);

    useEffect(() => {
        if (busy) return;
        if (!answer?.stale) {
            asked.current = 0;
            return;
        }
        if (asked.current >= MAX_FOLLOW_UPS) return;
        const timer = window.setTimeout(() => {
            asked.current += 1;
            ask();
        }, FOLLOW_UP_MS);
        return () => window.clearTimeout(timer);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [answer, busy]);
}
