import { useHttp } from '@inertiajs/react';
import { useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';
import type { ContainerOperation } from './types';

export function useDockerChanges(serverId: number, onSettled: () => void) {
    const http = useHttp<Record<string, never>, { message: string }>({});
    /** The ID being changed; one change runs at a time. */
    const [pending, setPending] = useState<string | null>(null);

    const callbacks = {
        onSuccess: (response: { message: string }) => {
            toast.success(response.message);
            onSettled();
        },
        onError: (errors: Record<string, unknown>) => {
            const [first] = Object.values(errors).flat();
            toast.error(typeof first === 'string' ? first : 'Nothing was changed.');
        },
        onHttpException: (response: { data: unknown }) => {
            toast.error(errorMessage(response.data) ?? 'Nothing was changed.');
            onSettled();
        },
        onNetworkError: () => {
            toast.error('The panel did not answer. Refresh to see what changed.');
        },
        onFinish: () => setPending(null),
    };

    /** `path` is below `/servers/{server}/docker`; `key` marks what `pending` reports. */
    const submit = (key: string, method: 'post' | 'delete', path: string, body: object = {}) => {
        if (http.processing) return;
        setPending(key);
        http.transform(() => body as never);
        void http[method](`/servers/${serverId}/docker${path}`, callbacks).catch(() => setPending(null));
    };

    const container = (id: string) => `/containers/${encodeURIComponent(id)}`;

    const operate = (id: string, operation: ContainerOperation) =>
        submit(id, 'post', `${container(id)}/operations`, { operation });

    const remove = (id: string, options: { force: boolean; volumes: boolean }) => {
        const query = new URLSearchParams({ force: String(options.force), volumes: String(options.volumes) });
        submit(id, 'delete', `${container(id)}?${query}`);
    };

    return { operate, remove, submit, pending, processing: http.processing };
}
