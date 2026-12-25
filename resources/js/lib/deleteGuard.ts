import { router } from '@inertiajs/react';

/** Drops a repeat of an Inertia DELETE still in flight: the first request removes the row, so the second only 404s. */
export function installDeleteGuard() {
    const inFlight = new Map<string, string>();

    router.on('before', (event) => {
        const { id, method, url, data } = event.detail.visit;
        if (method !== 'delete') return;
        const key = `${url.pathname}${url.search} ${JSON.stringify(data)}`;
        if ([...inFlight.values()].includes(key)) return false;
        inFlight.set(String(id), key);
    });
    router.on('finish', (event) => {
        inFlight.delete(String((event.detail.visit as { id?: string }).id));
    });
}
