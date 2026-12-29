import { CircleCheck, CircleX, RefreshCw } from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { usePage } from '@inertiajs/react';
import { echo, echoIsConfigured } from '@laravel/echo-react';
import { type ReactNode, useCallback, useContext, useEffect, useEffectEvent, useRef, useState } from 'react';
import { DashboardRealtimeConnected } from '../../hooks/useDashboardRealtime';
import { csrfToken } from '../../lib/csrfToken';
import { errorMessage } from '../../lib/errorMessage';
import { Button } from '../ui/button';
import { PairingApproval, type PairingPhone } from './PairingApproval';
import type { TokenScope } from './tokenScopes';

interface Pairing {
    id: number;
    code: string;
    qr_payload: string;
    panel_url: string;
    scopes: string[];
    expires_at: string;
}

const LOOPBACK = /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(:|\/|$)/i;

const secondsUntil = (time: string) => Math.max(0, Math.ceil((new Date(time).getTime() - Date.now()) / 1000));

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;

const POLL_MS = 1000;

/** A one-use sign-in code for the phone app, then the approval of whichever phone scans it. */
export function PairPhone({ onConnected, onDone }: { onConnected: () => void; onDone: () => void }) {
    const [pairing, setPairing] = useState<Pairing>();
    const [left, setLeft] = useState(0);
    const [error, setError] = useState('');
    const [pending, setPending] = useState(false);
    const asked = useRef(false);
    const [phone, setPhone] = useState<PairingPhone>();

    const generate = useCallback(async () => {
        setPending(true);
        setError('');
        try {
            const response = await fetch('/settings/pairing-tokens', {
                method: 'POST',
                headers: {
                    Accept: 'application/json',
                    'Content-Type': 'application/json',
                    'X-XSRF-TOKEN': csrfToken(),
                },
                body: '{}',
            });
            if (!response.ok) {
                setError(
                    response.status === 429
                        ? 'Too many codes. Wait a minute and try again.'
                        : (errorMessage(await response.text()) ?? 'Could not create a pairing code.'),
                );
                return;
            }
            const next: Pairing = await response.json();
            setPhone(undefined);
            setPairing(next);
            setLeft(secondsUntil(next.expires_at));
        } catch {
            setError('Could not create a pairing code.');
        } finally {
            setPending(false);
        }
    }, []);

    useEffect(() => {
        // Each request makes a code and counts against the rate limit, so strict mode must not send two.
        if (asked.current) return;
        asked.current = true;
        void generate();
    }, [generate]);

    // A claim restarts the clock, so the phone's deadline replaces the code's.
    const deadline = phone?.expires_at ?? pairing?.expires_at;

    useEffect(() => {
        if (!deadline) return;
        setLeft(secondsUntil(deadline));
        const timer = setInterval(() => setLeft(secondsUntil(deadline)), 1000);
        return () => clearInterval(timer);
    }, [deadline]);

    const id = pairing?.id;
    const status = phone?.status ?? 'waiting';
    const open = status === 'waiting' || status === 'claimed';
    const connected = status === 'approved' || status === 'consumed';

    const userId = usePage<{ auth?: { user?: { id: number } | null } }>().props.auth?.user?.id;
    // The phone's moves are pushed to this user alone, so a connection is all it takes.
    const live = useContext(DashboardRealtimeConnected);
    const [changes, setChanges] = useState(0);
    const onChanged = useEffectEvent((event: { id: number }) => {
        if (event.id === id) setChanges((count) => count + 1);
    });
    useEffect(() => {
        if (userId == null || !echoIsConfigured()) return;
        const channel = echo<'reverb'>().private(`user.${userId}`);
        const listener = (event: { id: number }) => onChanged(event);
        channel.listen('.pairing.changed', listener);
        return () => {
            channel.stopListening('.pairing.changed', listener);
        };
    }, [userId]);

    useEffect(() => {
        if (!id || !open) return;
        let stopped = false;
        let timer: ReturnType<typeof setTimeout>;
        const poll = async () => {
            try {
                const response = await fetch(`/settings/pairing-tokens/${id}/status`, {
                    headers: { Accept: 'application/json' },
                    cache: 'no-store',
                });
                if (response.ok) {
                    const next: PairingPhone = await response.json();
                    if (!stopped) setPhone(next);
                }
            } catch {
                // The next poll tries again.
            }
            if (!stopped && !live) timer = setTimeout(poll, POLL_MS);
        };
        // Once when pushed, which also covers a change that came before the listener.
        if (live) void poll();
        else timer = setTimeout(poll, POLL_MS);
        return () => {
            stopped = true;
            clearTimeout(timer);
        };
    }, [id, open, live, changes]);

    useEffect(() => {
        if (connected) onConnected();
    }, [connected, onConnected]);

    async function decide(action: 'approve' | 'deny', scopes?: TokenScope[]) {
        setPending(true);
        setError('');
        try {
            const response = await fetch(`/settings/pairing-tokens/${id}/${action}`, {
                method: 'POST',
                headers: {
                    Accept: 'application/json',
                    'Content-Type': 'application/json',
                    'X-XSRF-TOKEN': csrfToken(),
                },
                body: JSON.stringify({ scopes }),
            });
            if (!response.ok) {
                setError(errorMessage(await response.text()) ?? 'Could not answer the phone.');
                return;
            }
            setPhone(await response.json());
        } catch {
            setError('Could not answer the phone.');
        } finally {
            setPending(false);
        }
    }

    const expired = status === 'expired' || (!!pairing && open && left === 0);

    const alert = error && (
        <p role="alert" className="text-destructive">
            {error}
        </p>
    );

    if (phone && connected) {
        return (
            <Outcome icon={<CircleCheck className="size-10 text-success" />} title={`Connected: ${phone.device_name}`}>
                <Button type="button" onClick={onDone}>
                    Done
                </Button>
            </Outcome>
        );
    }

    if (status === 'denied') {
        return (
            <Outcome
                icon={<CircleX className="size-10 text-destructive" />}
                title="Denied — phone was not granted access"
            >
                <Button type="button" variant="outline" disabled={pending} onClick={() => void generate()}>
                    <RefreshCw /> New code
                </Button>
                {alert}
            </Outcome>
        );
    }

    if (phone && status === 'claimed' && !expired) {
        return (
            <div data-testid="pair-phone" className="flex flex-col items-center gap-3 text-xs leading-5">
                <PairingApproval
                    phone={phone}
                    countdown={clock(left)}
                    pending={pending}
                    onAllow={(scopes) => void decide('approve', scopes)}
                    onDeny={() => void decide('deny')}
                />
                {alert}
            </div>
        );
    }

    return (
        <div data-testid="pair-phone" className="flex flex-col items-center gap-3 text-xs leading-5">
            {/* Always black on white, with the quiet zone inside the SVG, so cameras read it in either theme. */}
            <div className="relative aspect-square w-full max-w-[272px] overflow-hidden rounded-xl border bg-white">
                {pairing && (
                    <QRCodeSVG
                        value={pairing.qr_payload}
                        level="M"
                        marginSize={4}
                        bgColor="#ffffff"
                        fgColor="#000000"
                        title="Pairing QR code"
                        className={expired ? 'size-full opacity-10' : 'size-full'}
                    />
                )}
                {(!pairing || expired) && (
                    <p className="absolute inset-0 flex items-center justify-center font-medium text-black">
                        {expired ? 'Code expired' : error ? 'No code' : 'Creating code…'}
                    </p>
                )}
            </div>

            <div className="flex items-center gap-2">
                {pairing && (
                    <p data-testid="pair-countdown" className="text-muted-foreground tabular-nums">
                        {expired ? 'Regenerate to get a new one' : `Expires in ${clock(left)}`}
                    </p>
                )}
                <Button
                    type="button"
                    variant="outline"
                    size="icon"
                    className="size-8"
                    aria-label="Regenerate code"
                    title="Regenerate code"
                    disabled={pending}
                    onClick={() => void generate()}
                >
                    <RefreshCw className={pending ? 'animate-spin' : undefined} />
                </Button>
            </div>

            {alert}

            {pairing && (
                <>
                    <p className="text-center text-muted-foreground">
                        In the OpenOxide app, tap Scan QR code. You then allow the phone here before it gets any access.
                    </p>
                    <p className="max-w-full text-center break-all text-muted-foreground">
                        Panel: <span className="font-mono">{pairing.panel_url}</span>
                    </p>
                    {LOOPBACK.test(pairing.panel_url) && (
                        <p role="alert" className="text-center text-warning">
                            A phone cannot reach this address. Set the panel’s public URL first.
                        </p>
                    )}
                </>
            )}
        </div>
    );
}

function Outcome({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
    return (
        <div
            data-testid="pair-outcome"
            className="flex animate-in flex-col items-center gap-3 py-8 text-center text-xs leading-5 duration-300 fade-in zoom-in-95"
        >
            {icon}
            <p role="status" className="text-sm font-medium text-foreground">
                {title}
            </p>
            {children}
        </div>
    );
}
