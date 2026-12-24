import Pusher, { type Channel, type Options } from 'pusher-js';

const RECONNECT_MS = 3000;
const MAX_RECONNECT_MS = 10_000;
/** How many attempts keep the short delay, enough to span a restart of the panel. */
const QUICK_ATTEMPTS = 4;
const MAX_AUTH_RETRY_MS = 15_000;
const UNKNOWN_APP_KEY = 4001;

interface ConnectionError {
    data?: { code?: number };
    error?: { data?: { code?: number } };
}

/**
 * pusher-js gives a dropped socket one quick retry and then waits 15 seconds or more. This retries
 * every few seconds until it is connected again, resting while the tab is hidden or offline.
 */
function reconnectQuickly(pusher: Pusher) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let attempts = 0;
    let rejected = false;

    const wanted = () => !rejected && pusher.connection.state !== 'connected' && !document.hidden && navigator.onLine;

    function cancel() {
        clearTimeout(timer);
        timer = undefined;
    }

    function schedule() {
        if (timer !== undefined || !wanted()) return;
        const delay = Math.min(RECONNECT_MS + Math.max(0, attempts - QUICK_ATTEMPTS) * 1500, MAX_RECONNECT_MS);
        // Jitter, so every tab doesn't hit a restarted server at once.
        timer = setTimeout(retry, delay * (0.8 + Math.random() * 0.2));
    }

    function retry() {
        cancel();
        if (!wanted()) return;
        attempts += 1;
        pusher.disconnect();
        pusher.connect();
        schedule();
    }

    pusher.connection.bind('state_change', ({ current }: { current: string }) => {
        if (current !== 'connected') return schedule();
        cancel();
        attempts = 0;
    });
    pusher.connection.bind('error', (event: ConnectionError) => {
        if ((event.data?.code ?? event.error?.data?.code) !== UNKNOWN_APP_KEY) return;
        rejected = true;
        cancel();
    });
    document.addEventListener('visibilitychange', retry);
    window.addEventListener('online', retry);
    schedule();
}

/** pusher-js never retries a failed channel authorization; a refusal stays final, a failure doesn't. */
function retryFailedAuth(pusher: Pusher, channel: Channel) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let attempts = 0;

    channel.bind('pusher:subscription_succeeded', () => {
        clearTimeout(timer);
        attempts = 0;
    });
    channel.bind('pusher:subscription_error', ({ status }: { status?: number }) => {
        if (status && status < 500 && status !== 429) return;
        clearTimeout(timer);
        timer = setTimeout(
            () => {
                // Leaving the channel or a reconnect since the failure makes this retry moot.
                if (pusher.channel(channel.name) !== channel || pusher.connection.state !== 'connected') return;
                if (channel.subscribed || channel.subscriptionPending || channel.subscriptionCancelled) return;
                channel.subscribe();
            },
            Math.min(1000 * 2 ** attempts, MAX_AUTH_RETRY_MS),
        );
        attempts += 1;
    });
}

const watched = new WeakSet<Channel>();

/** The Pusher client handed to Echo, so every socket and channel recovers on its own. */
export class RecoveringPusher extends Pusher {
    constructor(key: string, options: Options) {
        super(key, options);
        reconnectQuickly(this);
    }

    subscribe(name: string): Channel {
        const channel = super.subscribe(name);
        if (!watched.has(channel)) {
            watched.add(channel);
            retryFailedAuth(this, channel);
        }
        return channel;
    }
}
