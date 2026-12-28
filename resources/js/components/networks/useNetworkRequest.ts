import { router } from '@inertiajs/react';
import { useRef, useState } from 'react';
import { toast } from '../../lib/toast';
import { type ApiResult, swarmRequest } from '../services/swarm/api';

type Refusal = Extract<ApiResult<unknown>, { ok: false }>;

/** One change at a time; a refusal nobody handles is toasted. */
export function useNetworkRequest() {
    const sending = useRef(false);
    const [processing, setProcessing] = useState(false);

    async function send<T = unknown>(
        method: 'POST' | 'PATCH' | 'DELETE',
        url: string,
        {
            body,
            onDone,
            onRefused = ({ message }) => toast.error(message),
        }: { body?: unknown; onDone?: (data: T) => void; onRefused?: (refusal: Refusal) => void } = {},
    ) {
        if (sending.current) return;
        sending.current = true;
        setProcessing(true);
        const result = await swarmRequest<T>(method, url, body);
        sending.current = false;
        setProcessing(false);
        if (!result.ok) return onRefused(result);
        // Pages prefetched before the change would show the old network.
        router.flushAll();
        onDone?.(result.data);
    }

    return { send, processing };
}
