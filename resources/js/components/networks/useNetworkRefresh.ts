import { useEffect } from 'react';
import { useStableCallback } from '../../hooks/useStableCallback';

const SETTLING_MS = 5_000;
/** Handshakes and counters are read once a minute and are not broadcast. */
const STEADY_MS = 30_000;

/** Asks again on a timer: sooner while a sync is under way. */
export function useNetworkRefresh(refresh: () => void, { active, settling }: { active: boolean; settling: boolean }) {
    const run = useStableCallback(refresh);

    useEffect(() => {
        if (!active) return;
        const timer = window.setInterval(() => !document.hidden && run(), settling ? SETTLING_MS : STEADY_MS);
        return () => window.clearInterval(timer);
    }, [active, settling, run]);
}
