import { Smartphone } from 'lucide-react';
import { useId, useState } from 'react';
import { Button } from '../ui/button';
import { Checkbox } from '../ui/checkbox';
import { SCOPES, type TokenScope } from './tokenScopes';

export interface PairingPhone {
    status: 'waiting' | 'claimed' | 'approved' | 'denied' | 'expired' | 'consumed';
    device_name: string | null;
    platform: 'android' | 'ios' | null;
    os_version: string | null;
    app_version: string | null;
    ip: string | null;
    scopes: TokenScope[];
    expires_at: string;
}

const PLATFORMS = { android: 'Android', ios: 'iOS' } as const;

/** The phone that scanned the code, waiting for its owner to let it in. */
export function PairingApproval({
    phone,
    countdown,
    pending,
    onAllow,
    onDeny,
}: {
    phone: PairingPhone;
    countdown: string;
    pending: boolean;
    onAllow: (scopes: TokenScope[]) => void;
    onDeny: () => void;
}) {
    const id = useId();
    const [scopes, setScopes] = useState(phone.scopes);
    const system = [phone.platform && PLATFORMS[phone.platform], phone.os_version].filter(Boolean).join(' ');
    const app = ['OpenOxide Mobile', phone.app_version].filter(Boolean).join(' ');

    return (
        <div
            data-testid="pair-approval"
            className="w-full animate-in rounded-xl border bg-card p-4 duration-300 fade-in zoom-in-95"
        >
            <div className="flex items-center gap-3">
                <span className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-primary/10 text-primary">
                    <Smartphone aria-hidden className="size-5" />
                </span>
                <div className="min-w-0">
                    <p role="status" className="truncate text-sm font-medium text-foreground">
                        {phone.device_name}
                    </p>
                    <p className="text-muted-foreground">{[system, app].filter(Boolean).join(' · ')}</p>
                </div>
            </div>
            <p className="mt-3 text-muted-foreground tabular-nums">
                {phone.ip && <>From {phone.ip} · </>}Expires in {countdown}
            </p>

            <fieldset className="mt-3 border-t pt-3">
                <legend className="sr-only">Requested access</legend>
                <p aria-hidden className="pb-1 font-medium text-foreground">
                    Requested access
                </p>
                {SCOPES.filter(({ value }) => phone.scopes.includes(value)).map(({ value, hint }) => (
                    <label key={value} htmlFor={`${id}-${value}`} className="flex items-start gap-3 py-1.5">
                        <Checkbox
                            id={`${id}-${value}`}
                            className="mt-0.5"
                            disabled={value === 'read'}
                            checked={scopes.includes(value)}
                            onCheckedChange={(checked) =>
                                setScopes((current) =>
                                    checked ? [...current, value] : current.filter((scope) => scope !== value),
                                )
                            }
                        />
                        <span className="min-w-0 flex-1">
                            <span className="block font-mono font-medium text-foreground">{value}</span>
                            <span className="block text-muted-foreground">{hint}</span>
                        </span>
                    </label>
                ))}
            </fieldset>

            <div className="mt-3 grid grid-cols-2 gap-2">
                <Button type="button" variant="outline" disabled={pending} onClick={onDeny}>
                    Deny
                </Button>
                <Button type="button" disabled={pending} onClick={() => onAllow(scopes)}>
                    Allow
                </Button>
            </div>
            <p className="mt-3 text-muted-foreground">Only allow a phone you just scanned with yourself.</p>
        </div>
    );
}
