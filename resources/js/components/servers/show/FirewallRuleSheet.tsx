import { Loader2 } from 'lucide-react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { SHEET_INPUT_CLS, SheetField } from '../../shared/SheetFields';
import { Button } from '../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';
import { type NewRule, Segments, type useFirewallChanges } from './FirewallControls';

interface Draft {
    action: NewRule['action'];
    port: string;
    portEnd: string;
    protocol: 'tcp' | 'udp' | 'any';
    source: string;
}

/** Ports are typed, not stepped through. */
const PORT_INPUT_CLS = cn(
    SHEET_INPUT_CLS,
    'appearance-none font-mono text-[13px] tabular-nums [-moz-appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none',
);

const EMPTY: Draft = { action: 'allow', port: '', portEnd: '', protocol: 'tcp', source: '' };

export function FirewallRuleSheet({
    open,
    onClose,
    kind,
    sshPort,
    changes,
}: {
    open: boolean;
    onClose: () => void;
    kind: 'ufw' | 'firewalld';
    sshPort: number;
    changes: ReturnType<typeof useFirewallChanges>;
}) {
    const [draft, setDraft] = useState<Draft>(EMPTY);
    const portInput = useRef<HTMLInputElement>(null);
    const [errors, setErrors] = useState<Record<string, string>>({});

    useEffect(() => {
        if (!open) return;
        setDraft(EMPTY);
        setErrors({});
    }, [open]);

    const set = (patch: Partial<Draft>) => setDraft((current) => ({ ...current, ...patch }));
    const presets = [
        { label: 'SSH', port: sshPort },
        { label: 'HTTP', port: 80 },
        { label: 'HTTPS', port: 443 },
    ];
    const ports = draft.portEnd ? `${draft.port}-${draft.portEnd}` : draft.port;
    const preview = draft.port
        ? `${draft.action} ${ports}${draft.protocol === 'any' ? '' : `/${draft.protocol}`} from ${draft.source.trim() || 'anywhere'}`
        : '';

    const submit = (event: FormEvent) => {
        event.preventDefault();
        setErrors({});
        changes.send(
            {
                kind: 'add',
                rule: {
                    action: draft.action,
                    port: Number(draft.port),
                    port_end: draft.portEnd ? Number(draft.portEnd) : null,
                    protocol: draft.protocol === 'any' ? null : draft.protocol,
                    source: draft.source.trim() || null,
                },
            },
            { onDone: onClose, onInvalid: setErrors },
        );
    };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            {/* The floating panel is inset from the right, so a full-width one would hang off a phone. */}
            <SheetContent
                side="right"
                initialFocus={portInput}
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="pr-8">New rule</SheetTitle>
                    <SheetDescription>Applies to incoming connections.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
                        <div className="grid grid-cols-3 gap-2" role="group" aria-label="Presets">
                            {presets.map((preset) => {
                                const chosen =
                                    draft.action === 'allow' &&
                                    draft.protocol === 'tcp' &&
                                    draft.port === String(preset.port) &&
                                    draft.portEnd === '';

                                return (
                                    <button
                                        key={preset.label}
                                        type="button"
                                        aria-pressed={chosen}
                                        onClick={() =>
                                            set({
                                                action: 'allow',
                                                port: String(preset.port),
                                                portEnd: '',
                                                protocol: 'tcp',
                                            })
                                        }
                                        className={cn(
                                            'flex h-9 min-w-0 cursor-pointer items-center justify-between gap-2 rounded-md border px-3 text-xs font-medium transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                                            chosen
                                                ? 'border-foreground/40 bg-muted text-foreground'
                                                : 'border-border bg-card text-foreground hover:bg-accent',
                                        )}
                                    >
                                        {preset.label}{' '}
                                        <span className="font-mono font-normal text-muted-foreground tabular-nums">
                                            {preset.port}
                                        </span>
                                    </button>
                                );
                            })}
                        </div>
                        <div className="grid grid-cols-2 gap-x-4 gap-y-5">
                            <SheetField label="Port" htmlFor="rule-port" error={errors.port}>
                                <input
                                    ref={portInput}
                                    id="rule-port"
                                    type="number"
                                    inputMode="numeric"
                                    min={1}
                                    max={65535}
                                    required
                                    value={draft.port}
                                    onChange={(event) => set({ port: event.target.value })}
                                    placeholder="8080"
                                    className={PORT_INPUT_CLS}
                                />
                            </SheetField>
                            <SheetField label="To port" htmlFor="rule-port-end" optional error={errors.port_end}>
                                <input
                                    id="rule-port-end"
                                    type="number"
                                    inputMode="numeric"
                                    min={1}
                                    max={65535}
                                    value={draft.portEnd}
                                    onChange={(event) => set({ portEnd: event.target.value })}
                                    placeholder="8090"
                                    className={PORT_INPUT_CLS}
                                />
                            </SheetField>
                            <SheetField label="Action" error={errors.action}>
                                <Segments
                                    label="Action"
                                    value={draft.action}
                                    options={[
                                        { value: 'allow', label: 'Allow' },
                                        { value: 'deny', label: 'Deny' },
                                    ]}
                                    onChange={(action) => set({ action })}
                                    className="h-9"
                                    buttonClassName="flex-1"
                                />
                            </SheetField>
                            <SheetField label="Protocol" error={errors.protocol}>
                                <Segments<Draft['protocol']>
                                    label="Protocol"
                                    value={draft.protocol}
                                    options={[
                                        { value: 'tcp', label: 'TCP' },
                                        { value: 'udp', label: 'UDP' },
                                        // firewalld has no rule for a port without its protocol.
                                        ...(kind === 'ufw' ? [{ value: 'any' as const, label: 'Both' }] : []),
                                    ]}
                                    onChange={(protocol) => set({ protocol })}
                                    className="h-9"
                                    buttonClassName="flex-1"
                                />
                            </SheetField>
                        </div>
                        <SheetField
                            label="Source"
                            htmlFor="rule-source"
                            optional
                            error={errors.source}
                            hint="An address or CIDR block. Empty means anywhere."
                        >
                            <input
                                id="rule-source"
                                value={draft.source}
                                onChange={(event) => set({ source: event.target.value })}
                                placeholder="10.0.0.0/8"
                                autoComplete="off"
                                spellCheck={false}
                                className={cn(SHEET_INPUT_CLS, 'font-mono text-[13px]')}
                            />
                        </SheetField>
                        <p
                            aria-live="polite"
                            className={cn(
                                'rounded-md border border-border bg-muted/40 px-3 py-2.5 text-xs/5 break-words',
                                preview ? 'font-mono text-foreground' : 'text-muted-foreground',
                            )}
                        >
                            {preview || 'Enter a port to preview the rule.'}
                        </p>
                        {errors.error && (
                            <p role="alert" className="text-xs text-destructive">
                                {errors.error}
                            </p>
                        )}
                    </div>
                    <SheetFooter>
                        <Button type="button" variant="outline" onClick={onClose}>
                            Cancel
                        </Button>
                        <Button type="submit" disabled={changes.processing || !draft.port}>
                            {changes.processing && <Loader2 className="animate-spin" />}
                            Add rule
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
