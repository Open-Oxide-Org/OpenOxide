import {
    type KeyboardEvent,
    type MouseEvent,
    type Ref,
    useImperativeHandle,
    useLayoutEffect,
    useRef,
    useState,
} from 'react';
import { cn } from '../../lib/utils';

export const OTP_LENGTH = 6;

const digitsOf = (text: string) => text.replace(/\D/g, '').slice(0, OTP_LENGTH);

/** One real input under six drawn boxes, so paste, one-time-code autofill and screen readers work as usual. */
export function OtpInput({
    ref,
    id,
    value,
    onChange,
    label,
    error,
    describedBy,
    autoFocus,
}: {
    ref?: Ref<HTMLInputElement>;
    id: string;
    value: string;
    onChange: (code: string) => void;
    label: string;
    error?: boolean;
    describedBy?: string;
    autoFocus?: boolean;
}) {
    const field = useRef<HTMLInputElement>(null);
    useImperativeHandle(ref, () => field.current!, []);
    const [caret, setCaret] = useState(0);
    const active = Math.min(caret, value.length, OTP_LENGTH - 1);

    // A filled box is selected rather than sat beside, so typing replaces its digit.
    const select = (input: HTMLInputElement, index: number) => {
        const last = Math.min(input.value.length, OTP_LENGTH - 1);
        const start = Math.max(0, Math.min(index, last));
        input.setSelectionRange(start, Math.min(start + 1, input.value.length));
        setCaret(start);
    };

    // A value set from outside (paste, reset) moves the caret without a select event.
    useLayoutEffect(() => {
        const input = field.current;
        if (input && document.activeElement === input && input.selectionStart === input.selectionEnd)
            select(input, input.selectionStart ?? 0);
    }, [value]);

    const move = (e: KeyboardEvent<HTMLInputElement>) => {
        if (e.ctrlKey || e.metaKey || e.altKey) return;
        const target = { ArrowLeft: active - 1, ArrowRight: active + 1, Home: 0, End: OTP_LENGTH }[e.key];
        if (target !== undefined) {
            e.preventDefault();
            select(e.currentTarget, target);
        } else if (e.key.length === 1 && !/\d/.test(e.key)) {
            e.preventDefault();
        }
    };

    // The hidden text does not line up with the boxes, so the click position picks the box.
    const pick = (e: MouseEvent<HTMLInputElement>) => {
        const { left, width } = e.currentTarget.getBoundingClientRect();
        select(e.currentTarget, Math.floor(((e.clientX - left) / width) * OTP_LENGTH));
    };

    return (
        <div className="group/otp relative">
            <input
                ref={field}
                id={id}
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                spellCheck={false}
                autoFocus={autoFocus}
                required
                aria-label={label}
                aria-invalid={error || undefined}
                aria-describedby={error ? describedBy : undefined}
                value={value}
                onChange={(e) => onChange(digitsOf(e.target.value))}
                onKeyDown={move}
                onClick={pick}
                onSelect={({ currentTarget: input }) => {
                    const { selectionStart: start, selectionEnd: end } = input;
                    if (start === null) return;
                    if (start === end) select(input, start);
                    else setCaret(start);
                }}
                // A pasted code replaces everything, wherever the caret is.
                onPaste={(e) => {
                    const code = digitsOf(e.clipboardData.getData('text'));
                    if (code.length < OTP_LENGTH) return;
                    e.preventDefault();
                    onChange(code);
                }}
                className="absolute inset-0 z-10 size-full cursor-text text-base opacity-0"
            />
            <div aria-hidden className="grid grid-cols-6 gap-2">
                {Array.from({ length: OTP_LENGTH }, (_, index) => (
                    <span
                        key={index}
                        data-slot="otp-box"
                        data-active={index === active || undefined}
                        className={cn(
                            'flex h-11 items-center justify-center rounded-md border bg-background/60 font-mono text-lg text-foreground transition-colors duration-150',
                            error ? 'border-destructive ring-1 ring-destructive/30' : 'border-input',
                            index === active &&
                                (error
                                    ? 'group-focus-within/otp:ring-2 group-focus-within/otp:ring-destructive/40'
                                    : 'group-focus-within/otp:border-ring group-focus-within/otp:ring-2 group-focus-within/otp:ring-ring/30'),
                        )}
                    >
                        {value[index] ??
                            (index === active && (
                                <span className="hidden h-5 w-px animate-pulse bg-foreground group-focus-within/otp:block motion-reduce:animate-none" />
                            ))}
                    </span>
                ))}
            </div>
        </div>
    );
}
