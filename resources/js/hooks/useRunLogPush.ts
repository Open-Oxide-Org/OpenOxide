import { usePage } from '@inertiajs/react';
import { echo, echoIsConfigured } from '@laravel/echo-react';
import { useEffect, useEffectEvent } from 'react';

const EVENT = '.run.log';

type RunLogEvent = { source: 'schedule' | 'workflow'; id: number };

/**
 * Calls `onGrow` whenever a running command's log gains output. The shell holds the user's channel,
 * so this only adds and removes its own listener; polling stays as the fallback.
 */
export function useRunLogPush(source: RunLogEvent['source'], id: number | undefined, onGrow: () => void) {
    const userId = usePage<{ auth?: { user?: { id: number } | null } }>().props.auth?.user?.id;
    const grown = useEffectEvent(onGrow);

    useEffect(() => {
        if (!echoIsConfigured() || userId == null || id === undefined) return;
        const channel = echo().private(`user.${userId}`);
        const listener = (event: RunLogEvent) => {
            if (event.source === source && event.id === id) grown();
        };
        channel.listen(EVENT, listener);
        return () => {
            channel.stopListening(EVENT, listener);
        };
    }, [userId, source, id]);
}
