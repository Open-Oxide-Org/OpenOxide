import { router } from '@inertiajs/react';
import { useEffect, useRef } from 'react';

// The same chunks Inertia resolves pages from, so a warmed page is not downloaded twice.
const pages = import.meta.glob('../pages/**/*.tsx');

function componentOf(data: unknown): string | undefined {
    const page = (typeof data === 'string' ? JSON.parse(data) : data) as { component?: string } | null;
    return page?.component;
}

/**
 * Inertia prefetches a page's data on hover but not its code, which would then load after the click.
 * This loads the code as soon as the data says which page it is.
 */
export function installPageChunkPrefetch() {
    router.on('prefetched', (event) => {
        try {
            const component = componentOf(event.detail.response.data);
            // A failed load is left to the visit itself to report.
            if (component) void pages[`../pages/${component}.tsx`]?.().catch(() => {});
        } catch {
            // Not a page response.
        }
    });
}

/** The delay `<Link prefetch>` waits, so sweeping the pointer across a list requests nothing. */
const HOVER_MS = 75;

/** `<Link prefetch>` for rows and cards that open a page with `router.visit`. */
export function useHoverPrefetch() {
    const timer = useRef<number>(undefined);
    useEffect(() => () => window.clearTimeout(timer.current), []);

    return (url: string) => ({
        onPointerEnter: () => {
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => router.prefetch(url, {}, { cacheFor: '5s' }), HOVER_MS);
        },
        onPointerLeave: () => window.clearTimeout(timer.current),
    });
}
