import { useHttp } from '@inertiajs/react';
import { useState } from 'react';
import { errorMessage } from '../../../../lib/errorMessage';
import { toast } from '../../../../lib/toast';

export type Fail2banRequest =
    | { kind: 'ban'; jail: string; ip: string }
    | { kind: 'unban'; jail: string; ip: string }
    | { kind: 'running'; running: boolean }
    | { kind: 'whitelist' };

/** A ban the panel only makes once the person confirms it. */
export interface BanQuestion {
    request: Extract<Fail2banRequest, { kind: 'ban' }>;
    message: string;
}

const CONFIRMABLE = ['bans_known_server', 'bans_connected_ssh'];

function errorCode(body: unknown): string | null {
    try {
        const parsed: unknown = typeof body === 'string' ? JSON.parse(body) : body;
        return (parsed as { code?: string } | null)?.code ?? null;
    } catch {
        return null;
    }
}

export function useFail2banChanges(serverId: number, onSettled: () => void) {
    const http = useHttp<Record<string, never>, { message: string }>({});
    const [question, setQuestion] = useState<BanQuestion | null>(null);

    const send = (
        request: Fail2banRequest,
        options: { acknowledged?: boolean; onDone?: () => void; onRefused?: (message: string) => void } = {},
    ) => {
        if (http.processing) return;
        const base = `/servers/${serverId}/fail2ban`;
        const callbacks = {
            onSuccess: (response: { message: string }) => {
                toast.success(response.message);
                options.onDone?.();
                onSettled();
            },
            onError: (errors: Record<string, unknown>) => {
                const [first] = Object.values(errors).flat();
                (options.onRefused ?? toast.error)(typeof first === 'string' ? first : 'Nothing was changed.');
            },
            onHttpException: (response: { data: unknown }) => {
                const message = errorMessage(response.data) ?? 'Nothing was changed.';
                if (request.kind === 'ban' && CONFIRMABLE.includes(errorCode(response.data) ?? '')) {
                    options.onDone?.();
                    setQuestion({ request, message });
                    return;
                }
                (options.onRefused ?? toast.error)(message);
                onSettled();
            },
            onNetworkError: () => {
                toast.error('The panel did not answer. Refresh to see what changed.');
            },
        };

        http.transform(() => {
            if (request.kind === 'ban') {
                return { ip: request.ip, acknowledged: options.acknowledged ?? false } as never;
            }
            return (request.kind === 'running' ? { running: request.running } : {}) as never;
        });

        const bans = (jail: string) => `${base}/jails/${encodeURIComponent(jail)}/bans`;
        const sent =
            request.kind === 'ban'
                ? http.post(bans(request.jail), callbacks)
                : request.kind === 'unban'
                  ? http.delete(`${bans(request.jail)}/${encodeURIComponent(request.ip)}`, callbacks)
                  : request.kind === 'running'
                    ? http.put(base, callbacks)
                    : http.post(`${base}/whitelist`, callbacks);
        void sent.catch(() => undefined);
    };

    return { send, processing: http.processing, question, dismiss: () => setQuestion(null) };
}
