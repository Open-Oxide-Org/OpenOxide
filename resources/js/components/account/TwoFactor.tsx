import { Dialog as DialogPrimitive } from '@base-ui/react/dialog';
import { router, useForm } from '@inertiajs/react';
import {
    Check,
    Copy,
    Download,
    Eye,
    EyeOff,
    LifeBuoy,
    type LucideIcon,
    RotateCcw,
    ShieldCheck,
    Smartphone,
} from 'lucide-react';
import { type FormEvent, type ReactNode, type RefObject, useEffect, useId, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { cn } from '../../lib/utils';
import { ConfirmDialog, DIALOG_BACKDROP_MOTION, DIALOG_POPUP_MOTION, RowTile, SectionHeader } from '../ListKit';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { OTP_LENGTH, OtpInput } from '../ui/otp-input';
import { FieldError } from './AccountForms';

interface PendingSetup {
    qrCode: string;
    key: string;
}

export interface TwoFactorProps {
    /** Present while an authenticator is being paired. */
    setup: PendingSetup | null;
    /** `null` until two-factor authentication is on. */
    recoveryCodes: string[] | null;
}

const endpoint = '/settings/two-factor';
const FEW_CODES = 2;

/** A request with no fields, tracking whether it is still in flight. */
function useAction() {
    const [busy, setBusy] = useState(false);
    const run = (method: 'post' | 'delete', url: string, onSuccess?: () => void) =>
        router.visit(url, {
            method,
            preserveScroll: true,
            preserveState: true,
            onStart: () => setBusy(true),
            onFinish: () => setBusy(false),
            onSuccess,
        });
    return { busy, run };
}

export function TwoFactor({ setup, recoveryCodes }: TwoFactorProps) {
    const enabled = recoveryCodes !== null;
    const { busy, run } = useAction();
    const [disabling, setDisabling] = useState(false);

    return (
        <>
            <SectionHeader title="Security" description="Protect how you sign in to your account." />

            <Group
                title="Two-factor authentication"
                description="Ask for a code from your phone as well as your password."
                status={
                    <span role="status" className="flex text-[13px] text-foreground">
                        <DotLabel tone={enabled ? 'success' : 'muted'}>{enabled ? 'Enabled' : 'Disabled'}</DotLabel>
                    </span>
                }
            >
                {enabled ? (
                    <Row icon={Smartphone} title="Authenticator app" description="Gives you a 6-digit code.">
                        <Button
                            type="button"
                            variant="destructive"
                            size="sm"
                            disabled={busy}
                            onClick={() => setDisabling(true)}
                        >
                            Disable
                        </Button>
                    </Row>
                ) : (
                    <div className="flex flex-col items-center px-6 py-10 text-center">
                        <RowTile className="size-11 rounded-xl">
                            <ShieldCheck aria-hidden className="size-5" strokeWidth={1.75} />
                        </RowTile>
                        <h4 className="mt-4 text-sm font-medium text-foreground">Add an authenticator app</h4>
                        <p className="mt-1 max-w-sm text-xs leading-5 text-balance text-muted-foreground">
                            Even with your password, nobody can sign in without your phone. Works with 1Password, Authy,
                            Google Authenticator and others.
                        </p>
                        <Button
                            type="button"
                            size="sm"
                            className="mt-5"
                            disabled={busy}
                            onClick={() => run('post', endpoint)}
                        >
                            {busy && !setup ? 'Starting…' : 'Set up'}
                        </Button>
                    </div>
                )}
            </Group>

            {enabled && <RecoveryCodes codes={recoveryCodes} />}

            <Enrollment
                setup={setup}
                codes={recoveryCodes}
                cancelling={busy}
                onCancel={() => !busy && run('delete', endpoint)}
            />

            <ConfirmDialog
                open={disabling}
                onClose={() => setDisabling(false)}
                onConfirm={() => run('delete', endpoint)}
                title="Disable two-factor authentication?"
                description="Your password alone will sign you in, and your other devices will be signed out."
                confirmLabel="Disable"
            />
        </>
    );
}

function Group({
    title,
    description,
    status,
    children,
}: {
    title: string;
    description: string;
    status: ReactNode;
    children: ReactNode;
}) {
    const id = useId();
    return (
        <section aria-labelledby={id} className="w-full min-w-0 shrink-0">
            <div className="flex items-end justify-between gap-4 pb-3">
                <div className="min-w-0">
                    <h3 id={id} className="text-sm font-medium text-foreground">
                        {title}
                    </h3>
                    <p className="mt-0.5 text-xs leading-5 text-muted-foreground">{description}</p>
                </div>
                <div className="shrink-0">{status}</div>
            </div>
            <div className="overflow-hidden rounded-xl border border-border/70 bg-card/40">{children}</div>
        </section>
    );
}

function Row({
    icon: Icon,
    title,
    description,
    children,
}: {
    icon: LucideIcon;
    title: string;
    description: string;
    children: ReactNode;
}) {
    return (
        <div className="flex items-center gap-3.5 px-4 py-3.5">
            <RowTile>
                <Icon aria-hidden className="size-4" strokeWidth={1.75} />
            </RowTile>
            <div className="min-w-0 flex-1">
                <h4 className="text-[13px] leading-5 font-medium text-foreground">{title}</h4>
                <p className="text-xs leading-5 text-muted-foreground">{description}</p>
            </div>
            <div className="flex shrink-0 items-center">{children}</div>
        </div>
    );
}

/** Pairs an authenticator, then holds the recovery codes up once before getting out of the way. */
function Enrollment({
    setup,
    codes,
    cancelling,
    onCancel,
}: {
    setup: PendingSetup | null;
    codes: string[] | null;
    cancelling: boolean;
    onCancel: () => void;
}) {
    const popup = useRef<HTMLDivElement>(null);
    const input = useRef<HTMLInputElement>(null);
    // Outlives `setup`, so confirming moves on to the codes and cancelling fades out with the QR code still drawn.
    const [pairing, setPairing] = useState(setup);
    if (setup && setup.key !== pairing?.key) setPairing(setup);

    const saving = codes !== null;
    const close = () => (saving ? setPairing(null) : onCancel());

    return (
        <DialogPrimitive.Root
            open={setup !== null || (saving && pairing !== null)}
            onOpenChange={(open) => !open && close()}
            // A stray click must not throw away a key that was just scanned.
            disablePointerDismissal
        >
            <DialogPrimitive.Portal>
                <DialogPrimitive.Backdrop
                    className={cn('fixed inset-0 z-50 bg-black/60 backdrop-blur-[1px]', DIALOG_BACKDROP_MOTION)}
                />
                <DialogPrimitive.Popup
                    ref={popup}
                    // On a phone, focusing the field would open the keyboard over the QR code.
                    initialFocus={() =>
                        window.matchMedia('(pointer: coarse)').matches ? popup.current : input.current
                    }
                    className={cn(
                        'fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden rounded-xl border border-border bg-card shadow-2xl outline-none',
                        DIALOG_POPUP_MOTION,
                    )}
                >
                    {saving ? (
                        <SaveCodes codes={codes} popup={popup} onDone={close} />
                    ) : (
                        pairing && (
                            <Pair
                                key={pairing.key}
                                setup={pairing}
                                input={input}
                                cancelling={cancelling}
                                onCancel={close}
                            />
                        )
                    )}
                </DialogPrimitive.Popup>
            </DialogPrimitive.Portal>
        </DialogPrimitive.Root>
    );
}

function StepHeading({ step, title, children }: { step: number; title: string; children: ReactNode }) {
    return (
        <>
            <p className="text-xs text-muted-foreground tabular-nums">Step {step} of 2</p>
            <DialogPrimitive.Title className="mt-1 text-base font-semibold text-foreground">
                {title}
            </DialogPrimitive.Title>
            <DialogPrimitive.Description className="mt-1 text-xs leading-5 text-muted-foreground">
                {children}
            </DialogPrimitive.Description>
        </>
    );
}

const stepBody = 'min-h-0 flex-1 overflow-y-auto px-6 pt-5 pb-6';
const stepFooter = 'flex shrink-0 items-center border-t border-border/70 bg-muted/30 px-6 py-3.5';

function Pair({
    setup,
    input,
    cancelling,
    onCancel,
}: {
    setup: PendingSetup;
    input: RefObject<HTMLInputElement | null>;
    cancelling: boolean;
    onCancel: () => void;
}) {
    const id = useId();
    const form = useForm({ code: '' });

    const submit = (e: FormEvent) => {
        e.preventDefault();
        form.post(`${endpoint}/confirm`, {
            preserveScroll: true,
            preserveState: true,
            onError: () => {
                form.reset();
                input.current?.focus();
            },
        });
    };

    return (
        <form onSubmit={submit} className="flex min-h-0 flex-col">
            <div className={stepBody}>
                <StepHeading step={1} title="Set up your authenticator app">
                    Scan the QR code with the app, then enter the code it shows.
                </StepHeading>

                <img
                    // Scanners need dark modules on white, in either theme.
                    src={`data:image/svg+xml;utf8,${encodeURIComponent(setup.qrCode)}`}
                    alt="QR code for your authenticator app"
                    className="mx-auto mt-5 size-48 rounded-lg border border-border bg-white [image-rendering:pixelated]"
                />

                <p className="mt-5 text-xs leading-5 text-muted-foreground">Can’t scan it? Enter this key instead.</p>
                <div className="mt-1.5 flex items-center justify-between gap-2 rounded-md border border-border/70 bg-muted/40 py-1.5 pr-1.5 pl-3">
                    {/* Spaced for reading only; the copy button gives the key as one word. */}
                    <code className="grid grid-cols-[repeat(4,auto)] gap-x-2 font-mono text-xs leading-5 text-foreground sm:grid-cols-[repeat(8,auto)]">
                        {setup.key.match(/.{1,4}/g)?.map((group, index) => (
                            <span key={index}>{group}</span>
                        ))}
                    </code>
                    <CopyButton text={setup.key} label="Copy setup key" />
                </div>

                <label htmlFor={id} className="mt-5 mb-1.5 block text-[13px] leading-5 font-medium text-foreground">
                    6-digit code
                </label>
                <OtpInput
                    ref={input}
                    id={id}
                    label="6-digit code"
                    value={form.data.code}
                    error={!!form.errors.code}
                    describedBy={`${id}-error`}
                    onChange={(code) => {
                        form.setData('code', code);
                        form.clearErrors();
                    }}
                />
                <div id={`${id}-error`} role="alert" className="mt-2 empty:hidden">
                    <FieldError message={form.errors.code} />
                </div>
            </div>

            <div className={cn(stepFooter, 'justify-between')}>
                <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    disabled={cancelling || form.processing}
                    onClick={onCancel}
                >
                    Cancel
                </Button>
                <Button
                    type="submit"
                    size="sm"
                    disabled={form.data.code.length !== OTP_LENGTH || form.processing || cancelling}
                >
                    {form.processing ? 'Verifying…' : 'Verify'}
                </Button>
            </div>
        </form>
    );
}

function SaveCodes({
    codes,
    popup,
    onDone,
}: {
    codes: string[];
    popup: RefObject<HTMLDivElement | null>;
    onDone: () => void;
}) {
    // The button that had focus went away with the last step.
    useEffect(() => popup.current?.focus(), [popup]);

    return (
        <>
            <div className={stepBody}>
                <StepHeading step={2} title="Save your recovery codes">
                    Two-factor authentication is on. If you lose your phone, each code signs you in once, so keep them
                    in a password manager.
                </StepHeading>

                <div className="mt-5 overflow-hidden rounded-lg border border-border/70">
                    <CodeList codes={codes} className="bg-muted/40 px-5 py-4" />
                    <div className="flex justify-end gap-1 border-t border-border/70 px-2 py-1.5">
                        <CopyButton text={asText(codes)} label="Copy recovery codes" />
                        <IconAction
                            label="Download recovery codes"
                            icon={Download}
                            onClick={() => downloadCodes(codes)}
                        />
                    </div>
                </div>
            </div>
            <div className={cn(stepFooter, 'justify-end')}>
                <Button type="button" size="sm" onClick={onDone}>
                    I’ve saved my codes
                </Button>
            </div>
        </>
    );
}

const asText = (codes: string[]) => `${codes.join('\n')}\n`;

function downloadCodes(codes: string[]) {
    const url = URL.createObjectURL(new Blob([asText(codes)], { type: 'text/plain' }));
    const link = document.createElement('a');
    link.href = url;
    link.download = 'openoxide-recovery-codes.txt';
    link.click();
    URL.revokeObjectURL(url);
}

function CodeList({ codes, className }: { codes: string[]; className?: string }) {
    return (
        <ul
            aria-label="Recovery codes"
            className={cn(
                'grid grid-cols-2 gap-x-4 gap-y-2.5 font-mono text-[13px] leading-5 text-foreground',
                className,
            )}
        >
            {codes.map((code) => (
                <li key={code}>{code}</li>
            ))}
        </ul>
    );
}

function RecoveryCodes({ codes }: { codes: string[] }) {
    const { busy, run } = useAction();
    const [revealed, setRevealed] = useState(false);
    const [regenerating, setRegenerating] = useState(false);
    const left = codes.length;
    const empty = left === 0;

    return (
        <Group
            title="Recovery codes"
            description="Sign in with one of these if you lose your phone."
            status={
                <span className="flex text-[13px] text-foreground">
                    <DotLabel tone={empty ? 'danger' : left <= FEW_CODES ? 'warning' : 'success'}>
                        <span className="tabular-nums">{left} left</span>
                    </DotLabel>
                </span>
            }
        >
            <Row
                icon={LifeBuoy}
                title="Backup codes"
                description={
                    empty
                        ? 'All used. Regenerate them.'
                        : left <= FEW_CODES
                          ? 'Running low. Regenerate them.'
                          : 'Each one works once.'
                }
            >
                <IconAction
                    label={revealed ? 'Hide recovery codes' : 'Show recovery codes'}
                    icon={revealed ? EyeOff : Eye}
                    disabled={empty}
                    onClick={() => setRevealed(!revealed)}
                />
                <CopyButton text={asText(codes)} label="Copy recovery codes" disabled={empty} />
                <IconAction
                    label="Download recovery codes"
                    icon={Download}
                    disabled={empty}
                    onClick={() => downloadCodes(codes)}
                />
                <IconAction
                    label="Regenerate recovery codes"
                    icon={RotateCcw}
                    disabled={busy}
                    onClick={() => setRegenerating(true)}
                />
            </Row>

            {revealed && !empty && (
                <CodeList codes={codes} className="border-t border-border/70 bg-muted/30 px-5 py-4 sm:grid-cols-4" />
            )}

            <ConfirmDialog
                open={regenerating}
                onClose={() => setRegenerating(false)}
                onConfirm={() => run('post', `${endpoint}/recovery-codes`, () => setRevealed(true))}
                title="Regenerate recovery codes?"
                description="Your current recovery codes stop working immediately."
                confirmLabel="Regenerate"
                tone="default"
            />
        </Group>
    );
}

function IconAction({
    label,
    icon: Icon,
    className,
    ...props
}: {
    label: string;
    icon: LucideIcon;
    className?: string;
    disabled?: boolean;
    onClick: () => void;
}) {
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7 text-muted-foreground"
            aria-label={label}
            title={label}
            {...props}
        >
            <Icon className={cn('size-3.5', className)} />
        </Button>
    );
}

function CopyButton({ text, label, disabled }: { text: string; label: string; disabled?: boolean }) {
    const [copied, setCopied] = useState(false);

    useEffect(() => {
        if (!copied) return;
        const timer = setTimeout(() => setCopied(false), 2000);
        return () => clearTimeout(timer);
    }, [copied]);

    return (
        <IconAction
            label={copied ? 'Copied' : label}
            icon={copied ? Check : Copy}
            className={copied ? 'text-success' : undefined}
            disabled={disabled}
            onClick={async () => setCopied(await copyText(text))}
        />
    );
}
