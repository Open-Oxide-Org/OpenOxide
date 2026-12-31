import '../css/app.css';
import { createInertiaApp, router } from '@inertiajs/react';
import { configureEcho, echo, echoIsConfigured } from '@laravel/echo-react';
import { AppShell } from './components/AppShell';
import { installTitleTooltips } from './components/ui/tooltip';
import { RecoveringPusher } from './lib/echoRecovery';
import { installDeleteGuard } from './lib/deleteGuard';
import { errorMessage } from './lib/errorMessage';
import { installPageChunkPrefetch } from './lib/pagePrefetch';
import { pageLoader } from './lib/pages';
import { reverbKey } from './lib/reverb';
import { toast } from './lib/toast';

installTitleTooltips();

if (reverbKey) {
    // Reverb is proxied through the panel's own origin (`/app/*`), so the browser needs no other port.
    const secure = window.location.protocol === 'https:';
    const port = Number(window.location.port || (secure ? 443 : 80));

    configureEcho({
        broadcaster: 'reverb',
        namespace: false,
        key: reverbKey,
        wsHost: window.location.hostname,
        wsPort: port,
        wssPort: port,
        forceTLS: secure,
        // Covers wss when `forceTLS` is set.
        enabledTransports: ['ws'],
        Pusher: RecoveringPusher,
    });
}

/** Pages that also open without an account, so they render outside the signed-in shell. */
const STANDALONE_PAGES = new Set(['Welcome', 'Error', 'AcceptInvitation', 'InvitationClosed']);

void createInertiaApp({
    serverHead: true,
    resolve: async (name) => {
        const load = pageLoader(name);
        if (!load) throw new Error(`Page not found: ${name}`);
        return (await load()).default as never;
    },
    progress: {
        color: '#F53003',
    },
    layout: (name) => {
        if (name.startsWith('auth/') || STANDALONE_PAGES.has(name)) {
            return undefined;
        }
        return AppShell;
    },
});

installDeleteGuard();
installPageChunkPrefetch();

// Prefetched pages embed shared props (active workspace, memberships), so any write may stale them all.
const mutating = new Set<string>();
router.on('before', (event) => {
    const { id, method, headers } = event.detail.visit;
    if (method !== 'get') {
        // Lets the server leave this tab out of broadcasts about its own write.
        const socket = echoIsConfigured() ? echo().socketId() : undefined;
        if (socket) headers['X-Socket-ID'] = socket;
        mutating.add(String(id));
        router.flushAll();
    }
});
router.on('finish', (event) => {
    const visit = event.detail.visit as { id?: string };
    if (mutating.delete(String(visit.id))) {
        router.flushAll();
    }
});

router.on('httpException', (event) => {
    if (![409, 422, 502].includes(event.detail.response.status)) {
        return;
    }
    const message = errorMessage(event.detail.response.data);
    if (message) {
        event.preventDefault();
        toast.error(message);
    }
});

if (import.meta.env.DEV && typeof document !== 'undefined') {
    document.addEventListener('laravel:restarted', (event) => {
        event.preventDefault();
        router.reload();
    });
}
