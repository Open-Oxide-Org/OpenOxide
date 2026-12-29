import { useHttp } from '@inertiajs/react';
import { type ReactNode, useRef, useState } from 'react';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, SlidingGroup } from '../../ListKit';

/** One choice out of a few, all visible at once. */
export function Segments<T extends string>({
    label,
    value,
    options,
    onChange,
    className,
    buttonClassName,
}: {
    label: string;
    value: T;
    options: { value: T; label: ReactNode; title?: string }[];
    onChange: (value: T) => void;
    className?: string;
    buttonClassName?: string;
}) {
    return (
        <SlidingGroup
            role="group"
            aria-label={label}
            activeKey={value}
            className={cn('flex shrink-0 items-center rounded-lg border border-border bg-card p-0.5', className)}
        >
            {options.map((option) => (
                <button
                    key={option.value}
                    type="button"
                    title={option.title}
                    data-active={value === option.value}
                    aria-pressed={value === option.value}
                    onClick={() => onChange(option.value)}
                    className={cn(
                        'relative z-10 flex h-full cursor-pointer items-center justify-center gap-1.5 rounded-md text-xs font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                        value === option.value ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                        buttonClassName,
                    )}
                >
                    {option.label}
                </button>
            ))}
        </SlidingGroup>
    );
}

export type FirewallChange =
    | { kind: 'toggle'; enabled: boolean; allowSsh?: boolean }
    | { kind: 'remove'; fingerprint: string; label: string };

/** A rule as the store endpoint takes it. */
export interface NewRule {
    action: 'allow' | 'deny';
    port: number;
    port_end: number | null;
    protocol: 'tcp' | 'udp' | null;
    source: string | null;
}

export type FirewallRequest = FirewallChange | { kind: 'add'; rule: NewRule };

/** A refusal the person can answer: open SSH first, or accept that only some addresses keep it. */
interface Question {
    request: FirewallRequest;
    code: 'ssh_not_allowed' | 'ssh_restricted';
    message: string;
}

function errorCode(body: unknown): string | null {
    try {
        const parsed: unknown = typeof body === 'string' ? JSON.parse(body) : body;
        return (parsed as { code?: string } | null)?.code ?? null;
    } catch {
        return null;
    }
}

const fieldErrors = (errors: Record<string, unknown>) =>
    Object.fromEntries(
        Object.entries(errors).map(([field, value]) => [field, String(Array.isArray(value) ? value[0] : value)]),
    );

export function useFirewallChanges(serverId: number, onSettled: () => void) {
    const http = useHttp<Record<string, never>, { warnings: string[] }>({});
    const [question, setQuestion] = useState<Question | null>(null);
    const removing = useRef(new Set<string>());

    const send = (
        request: FirewallRequest,
        options: {
            acknowledged?: boolean;
            onDone?: () => void;
            onInvalid?: (errors: Record<string, string>) => void;
        } = {},
    ) => {
        const acknowledged = options.acknowledged ?? false;
        const base = `/servers/${serverId}/firewall`;
        const callbacks = {
            onSuccess: (response: { warnings: string[] }) => {
                toast.success('Firewall updated');
                response.warnings.forEach((warning) => toast.info(warning));
                options.onDone?.();
                onSettled();
            },
            onError: (errors: Record<string, unknown>) => options.onInvalid?.(fieldErrors(errors)),
            onHttpException: (response: { data: unknown }) => {
                const code = errorCode(response.data);
                const message = errorMessage(response.data) ?? 'The firewall was not changed.';
                const askForSsh = code === 'ssh_not_allowed' && request.kind === 'toggle' && !request.allowSsh;
                if (askForSsh || code === 'ssh_restricted') {
                    options.onDone?.();
                    setQuestion({ request, code: askForSsh ? 'ssh_not_allowed' : 'ssh_restricted', message });
                    return;
                }
                toast.error(message);
                // The host may have changed, or the page's rules may be out of date.
                onSettled();
            },
            onNetworkError: () => {
                toast.error('The panel did not answer. Refresh to see the current rules.');
            },
        };

        http.transform(() => {
            if (request.kind === 'toggle') {
                return {
                    enabled: request.enabled,
                    allow_ssh: request.allowSsh ?? false,
                    acknowledge_restricted_ssh: acknowledged,
                } as never;
            }
            if (request.kind === 'add') {
                return { ...request.rule, acknowledge_restricted_ssh: acknowledged } as never;
            }
            return {} as never;
        });

        if (request.kind === 'remove') {
            if (removing.current.has(request.fingerprint)) return;
            removing.current.add(request.fingerprint);
        }
        const sent =
            request.kind === 'toggle'
                ? http.put(base, callbacks)
                : request.kind === 'add'
                  ? http.post(`${base}/rules`, callbacks)
                  : http.delete(
                        `${base}/rules/${request.fingerprint}${acknowledged ? '?acknowledge_restricted_ssh=true' : ''}`,
                        callbacks,
                    );
        void sent
            .catch(() => undefined)
            .finally(() => request.kind === 'remove' && removing.current.delete(request.fingerprint));
    };

    return { send, processing: http.processing, question, dismiss: () => setQuestion(null) };
}

export function FirewallDialogs({
    serverName,
    kind,
    pending,
    onClose,
    changes,
}: {
    serverName: string;
    kind: 'ufw' | 'firewalld';
    pending: FirewallChange | null;
    onClose: () => void;
    changes: ReturnType<typeof useFirewallChanges>;
}) {
    const { send, question, dismiss } = changes;
    const confirm = () => {
        if (pending) send(pending);
        onClose();
    };
    const enabling = pending?.kind === 'toggle' && pending.enabled;
    const docker = kind === 'firewalld' ? ' Starting or stopping firewalld can disturb Docker’s networking rules.' : '';

    return (
        <>
            <ConfirmDialog
                open={enabling}
                onClose={onClose}
                onConfirm={confirm}
                tone="default"
                title="Enable firewall"
                confirmLabel="Enable"
                description={`Connections no rule allows will be blocked on ${serverName}. SSH, the OpenOxide UDP port and Swarm ports are allowed first, and the firewall turns off again if the panel cannot reconnect.${docker}`}
            />
            <ConfirmDialog
                open={pending?.kind === 'toggle' && !pending.enabled}
                onClose={onClose}
                onConfirm={confirm}
                title="Disable firewall"
                confirmLabel="Disable"
                typeToConfirm={serverName}
                description={`Every listening port becomes reachable.${docker}`}
            />
            <ConfirmDialog
                open={pending?.kind === 'remove'}
                onClose={onClose}
                onConfirm={confirm}
                title="Delete rule"
                description={pending?.kind === 'remove' ? `Delete “${pending.label}” from ${serverName}?` : ''}
            />
            <ConfirmDialog
                open={question !== null}
                onClose={dismiss}
                onConfirm={() => {
                    if (!question) return;
                    const { request, code } = question;
                    dismiss();
                    if (code === 'ssh_not_allowed' && request.kind === 'toggle') {
                        send({ ...request, allowSsh: true });
                    } else {
                        send(request, { acknowledged: true });
                    }
                }}
                tone={question?.code === 'ssh_restricted' ? 'destructive' : 'default'}
                title={question?.code === 'ssh_restricted' ? 'SSH from some addresses only' : 'SSH is not allowed'}
                confirmLabel={question?.code === 'ssh_restricted' ? 'Continue anyway' : 'Allow SSH and enable'}
                description={question?.message ?? ''}
            />
        </>
    );
}
