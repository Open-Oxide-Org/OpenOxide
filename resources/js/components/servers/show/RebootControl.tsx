import { useHttp } from '@inertiajs/react';
import { X } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { ConfirmDialog } from '../../ListKit';
import { Button } from '../../ui/button';

export interface RebootTarget {
    id: number;
    name: string;
    is_local: boolean | null;
    swarm_state: string | null;
    swarm_role: 'manager' | 'worker' | null;
}

const NOTICE_SECONDS = 60;
const POLL_MS = 5000;
/** How long the page waits for the host before it says to look for yourself. */
const GIVE_UP_SECONDS = 600;

interface Pending {
    bootId: string;
    since: number;
}

export function useReboot(server: RebootTarget, onBack: () => void) {
    const url = `/servers/${server.id}/reboot`;
    const http = useHttp<Record<string, never>, { boot_id: string | null }>({});
    const poll = useHttp<Record<string, never>, { boot_id: string | null }>({});
    const [pending, setPending] = useState<Pending | null>(null);
    const [now, setNow] = useState(Date.now());

    const elapsed = pending ? Math.floor((now - pending.since) / 1000) : 0;
    const remaining = Math.max(0, NOTICE_SECONDS - elapsed);

    useEffect(() => {
        if (!pending) return;
        const tick = window.setInterval(() => setNow(Date.now()), 1000);
        return () => window.clearInterval(tick);
    }, [pending]);

    useEffect(() => {
        if (!pending || remaining > 0) return;
        const check = window.setInterval(() => {
            if (Date.now() - pending.since > GIVE_UP_SECONDS * 1000) {
                setPending(null);
                toast.error(`${server.name} has not come back yet. Check the host.`);
                return;
            }
            void poll
                .get(url, {
                    onSuccess: (response) => {
                        if (!response.boot_id || response.boot_id === pending.bootId) return;
                        setPending(null);
                        toast.success(`${server.name} is back online`);
                        onBack();
                    },
                    // Expected while the host, or the panel on it, is down.
                    onHttpException: () => false,
                    onNetworkError: () => false,
                })
                .catch(() => undefined);
        }, POLL_MS);
        return () => window.clearInterval(check);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [pending, remaining > 0]);

    const failed = (response: { data: unknown }) => {
        toast.error(errorMessage(response.data) ?? 'The server was not changed.');
    };

    const reboot = () => {
        http.transform(() => ({ confirm: server.name }) as never);
        void http.post(url, {
            onSuccess: (response) => {
                setNow(Date.now());
                setPending({ bootId: response.boot_id ?? '', since: Date.now() });
            },
            onHttpException: failed,
            onNetworkError: () => {
                toast.error('The panel did not answer.');
            },
        });
    };

    const cancelling = useRef(false);
    const cancel = () => {
        if (cancelling.current) return;
        cancelling.current = true;
        http.transform(() => ({}) as never);
        void http
            .delete(url, {
                onSuccess: () => {
                    setPending(null);
                    toast.success('Reboot cancelled');
                },
                onHttpException: failed,
                onNetworkError: () => {
                    toast.error('The panel did not answer.');
                },
            })
            .catch(() => undefined)
            .finally(() => {
                cancelling.current = false;
            });
    };

    return { pending: pending !== null, remaining, reboot, cancel };
}

export function RebootDialog({
    server,
    control,
    open,
    onClose,
}: {
    server: RebootTarget;
    control: ReturnType<typeof useReboot>;
    open: boolean;
    onClose: () => void;
}) {
    const warnings = [
        server.is_local ? 'This is the panel host: OpenOxide itself stops until the machine has booted.' : null,
        server.swarm_state === 'active' && server.swarm_role === 'manager'
            ? 'This is a Swarm manager. If it is the only one, the cluster cannot be managed until it is back.'
            : null,
    ].filter(Boolean);

    return (
        <ConfirmDialog
            open={open}
            onClose={onClose}
            onConfirm={() => {
                onClose();
                control.reboot();
            }}
            title={`Reboot ${server.name}?`}
            description="The server restarts in one minute, and everything on it stops until it is up again."
            confirmLabel="Reboot"
            typeToConfirm={server.name}
        >
            {warnings.map((warning) => (
                <p key={warning} className="mt-3 text-xs font-medium text-destructive">
                    {warning}
                </p>
            ))}
        </ConfirmDialog>
    );
}

export function RebootNotice({ control }: { control: ReturnType<typeof useReboot> }) {
    if (!control.pending) return null;
    return (
        <div
            role="status"
            className="flex shrink-0 items-center gap-3 rounded-lg border border-border bg-card px-3 py-2 text-xs"
        >
            <span className="min-w-0 flex-1 tabular-nums">
                {control.remaining > 0
                    ? `Rebooting in ${control.remaining}s`
                    : 'Rebooting. Waiting for the server to come back…'}
            </span>
            {control.remaining > 0 && (
                <Button
                    type="button"
                    variant="outline"
                    size="icon-sm"
                    className="size-7"
                    aria-label="Cancel reboot"
                    title="Cancel reboot"
                    onClick={control.cancel}
                >
                    <X className="size-3.5" />
                </Button>
            )}
        </div>
    );
}
