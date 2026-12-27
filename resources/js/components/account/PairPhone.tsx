import { RefreshCw } from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { csrfToken } from '../../lib/csrfToken';
import { errorMessage } from '../../lib/errorMessage';
import { Button } from '../ui/button';

interface Pairing {
    code: string;
    qr_payload: string;
    panel_url: string;
    scopes: string[];
    expires_at: string;
}

const LOOPBACK = /^https?:\/\/(localhost|127\.0\.0\.1|\[::1\])(:|\/|$)/i;

const secondsUntil = (time: string) => Math.max(0, Math.ceil((new Date(time).getTime() - Date.now()) / 1000));

const clock = (seconds: number) => `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;

/** A one-use sign-in code for the phone app, asked for as soon as this is shown. */
export function PairPhone() {
    const [pairing, setPairing] = useState<Pairing>();
    const [left, setLeft] = useState(0);
    const [error, setError] = useState('');
    const [pending, setPending] = useState(false);
    const asked = useRef(false);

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

    useEffect(() => {
        if (!pairing) return;
        const timer = setInterval(() => setLeft(secondsUntil(pairing.expires_at)), 1000);
        return () => clearInterval(timer);
    }, [pairing]);

    const expired = !!pairing && left === 0;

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

            {error && (
                <p role="alert" className="text-destructive">
                    {error}
                </p>
            )}

            {pairing && (
                <>
                    <p className="text-center text-muted-foreground">
                        In the OpenOxide app, tap Scan QR code. The phone signs itself in with{' '}
                        <span className="text-foreground">{pairing.scopes.join(', ')}</span> access. Nothing to copy.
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
