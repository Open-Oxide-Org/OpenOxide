import { usePage } from '@inertiajs/react';
import { useContext, useEffect, useEffectEvent } from 'react';
import { DashboardRealtimeConnected, INVALIDATED, type Invalidation } from './useDashboardRealtime';

/**
 * Whether changes to what is on screen are pushed to this viewer, so nothing needs polling. False
 * while the socket is down, and in a shared workspace, where only a resource's owner is told.
 */
export function useLiveUpdates(): boolean {
    const connected = useContext(DashboardRealtimeConnected);
    const solo = usePage<{ auth?: { workspaces?: { solo?: boolean } | null } }>().props.auth?.workspaces?.solo;
    return connected && solo === true;
}

/** Calls `onChange` for each pushed change of `scope`, for data a page fetches outside its props. */
export function useInvalidation(scope: Invalidation['scope'], onChange: (event: Invalidation) => void) {
    const changed = useEffectEvent(onChange);
    useEffect(() => {
        const listener = (event: Event) => {
            const { detail } = event as CustomEvent<Invalidation>;
            if (detail.scope === scope) changed(detail);
        };
        window.addEventListener(INVALIDATED, listener);
        return () => window.removeEventListener(INVALIDATED, listener);
    }, [scope]);
}
