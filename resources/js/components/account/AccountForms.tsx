import { useForm } from '@inertiajs/react';
import { Eye, EyeOff, Palette, Pencil, RotateCcw, Upload, User as UserIcon, X } from 'lucide-react';
import {
    type ChangeEvent,
    type ComponentProps,
    type FormEvent,
    type ReactNode,
    useEffect,
    useEffectEvent,
    useId,
    useRef,
    useState,
} from 'react';
import { readAvatarImage } from '../../lib/avatarImage';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

export interface AccountUser {
    id: number;
    name: string;
    email: string;
    /** A colour, a preset image, or where the uploaded image is served. */
    avatar_url?: string | null;
    created_at: string;
    two_factor_enabled?: boolean;
}

const PRESET_PALETTES: [string, string][] = [
    ['#6366f1', '#a5b4fc'],
    ['#0ea5e9', '#7dd3fc'],
    ['#10b981', '#6ee7b7'],
    ['#f59e0b', '#fde68a'],
    ['#ef4444', '#fca5a5'],
    ['#ec4899', '#f9a8d4'],
    ['#8b5cf6', '#c4b5fd'],
    ['#14b8a6', '#99f6e4'],
];

/** Local geometric avatars, so choosing one never makes a request to a third-party service. */
const PRESET_AVATARS = PRESET_PALETTES.map(([base, accent], index) => {
    const shapes = [
        `<circle cx="32" cy="26" r="11" fill="${accent}"/><path d="M10 64c2-14 12-22 22-22s20 8 22 22z" fill="${accent}"/>`,
        `<rect x="18" y="18" width="28" height="28" rx="6" fill="${accent}" transform="rotate(${15 + index * 7} 32 32)"/>`,
        `<path d="M32 12 52 48H12z" fill="${accent}"/>`,
        `<circle cx="24" cy="32" r="12" fill="${accent}" opacity=".9"/><circle cx="42" cy="32" r="12" fill="#fff" opacity=".35"/>`,
    ];
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="${base}"/>${shapes[index % shapes.length]}</svg>`;
    return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
});

function isSolidColorAvatar(val?: string | null): boolean {
    return !!val && val.startsWith('#');
}

export function useProfileForm(user: AccountUser) {
    const form = useForm({
        name: user.name,
        email: user.email,
        avatar: user.avatar_url ?? '',
    });

    const syncProfile = useEffectEvent(() => {
        const values = { name: user.name, email: user.email, avatar: user.avatar_url ?? '' };
        if (!form.isDirty) form.setData(values);
        form.setDefaults(values);
    });

    useEffect(() => {
        syncProfile();
    }, [user.name, user.email, user.avatar_url]);

    const submit = (e: Pick<FormEvent, 'preventDefault'>) => {
        e.preventDefault();
        form.patch('/settings/profile', {
            preserveScroll: true,
            preserveState: true,
            onSuccess: (page) => {
                // The server trims and lowercases, so adopt what was actually saved.
                const saved = (page.props.auth as { user: AccountUser }).user;
                const values = { name: saved.name, email: saved.email, avatar: saved.avatar_url ?? '' };
                form.setDefaults(values);
                form.setData(values);
            },
        });
    };

    const discard = () => {
        form.reset();
        form.clearErrors();
    };

    return { form, submit, discard };
}

export function usePasswordForm(onSaved?: () => void) {
    const form = useForm({
        current_password: '',
        password: '',
        password_confirmation: '',
    });

    const submit = (e: FormEvent) => {
        e.preventDefault();
        form.patch('/settings/password', {
            preserveScroll: true,
            preserveState: true,
            onSuccess: () => {
                discard();
                onSaved?.();
            },
        });
    };

    const discard = () => {
        form.reset();
        form.clearErrors();
    };

    return { form, submit, discard };
}

export function PasswordInput({ id, label, ...props }: ComponentProps<typeof Input> & { id: string; label: string }) {
    const [visible, setVisible] = useState(false);
    const actionLabel = `${visible ? 'Hide' : 'Show'} ${label.toLowerCase()}`;

    return (
        <div className="relative">
            <Input {...props} id={id} type={visible ? 'text' : 'password'} required className="pr-10" />
            <button
                type="button"
                aria-label={actionLabel}
                title={actionLabel}
                aria-controls={id}
                onClick={() => setVisible(!visible)}
                className="absolute top-1/2 right-1 flex size-7 -translate-y-1/2 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40"
            >
                {visible ? <EyeOff className="size-4" /> : <Eye className="size-4" />}
            </button>
        </div>
    );
}

type PasswordForm = ReturnType<typeof usePasswordForm>;

function PasswordFields({ password: { form, submit }, onCancel }: { password: PasswordForm; onCancel?: () => void }) {
    const id = useId();
    const filled = Object.values(form.data).every(Boolean);
    const field = (name: keyof typeof form.data, label: string, autoComplete: string, hint?: string) => (
        <Field label={label} htmlFor={`${id}-${name}`} hint={hint} error={form.errors[name]}>
            <PasswordInput
                id={`${id}-${name}`}
                label={label}
                minLength={name === 'password' ? 8 : undefined}
                autoComplete={autoComplete}
                aria-invalid={form.errors[name] ? true : undefined}
                value={form.data[name]}
                onChange={(e) => form.setData(name, e.target.value)}
            />
        </Field>
    );

    return (
        <form onSubmit={submit} className="space-y-4">
            {field('current_password', 'Current password', 'current-password')}
            {field('password', 'New password', 'new-password', 'At least 8 characters.')}
            {field('password_confirmation', 'Confirm new password', 'new-password')}
            <div className="flex items-center justify-end gap-2">
                {onCancel && (
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="size-8 text-muted-foreground"
                        aria-label="Cancel password change"
                        title="Cancel"
                        disabled={form.processing}
                        onClick={onCancel}
                    >
                        <X className="size-4" />
                    </Button>
                )}
                <Button type="submit" size="sm" disabled={!filled || form.processing}>
                    {form.processing ? 'Updating…' : 'Update password'}
                </Button>
            </div>
        </form>
    );
}

/** A one-line Password row whose edit button expands the change form in place. */
export function PasswordRow({
    password,
    open,
    onOpenChange,
}: {
    password: PasswordForm;
    open: boolean;
    onOpenChange: (open: boolean) => void;
}) {
    const panelId = useId();
    const editRef = useRef<HTMLButtonElement>(null);
    const panelRef = useRef<HTMLDivElement>(null);
    const wasOpen = useRef(open);
    const [attempt, setAttempt] = useState(0);

    const reveal = () => panelRef.current?.scrollIntoView({ block: 'nearest' });

    useEffect(() => {
        if (wasOpen.current === open) return;
        wasOpen.current = open;
        const target = open ? panelRef.current?.querySelector('input') : editRef.current;
        target?.focus({ preventScroll: true });
        // With reduced motion there is no transition end to wait for.
        if (open) reveal();
    }, [open]);

    const toggle = () => {
        if (open) password.discard();
        else setAttempt(attempt + 1);
        onOpenChange(!open);
    };

    return (
        <section>
            <div className="flex items-center gap-4">
                <div className="min-w-0 flex-1">
                    <h3 className="text-[13px] leading-5 font-medium text-foreground">Password</h3>
                    <p className="text-xs text-muted-foreground">Change your sign-in password</p>
                </div>
                <Button
                    ref={editRef}
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="size-8 text-muted-foreground"
                    aria-label="Change password"
                    title="Change password"
                    aria-expanded={open}
                    aria-controls={panelId}
                    disabled={password.form.processing}
                    onClick={toggle}
                >
                    <Pencil className="size-3.5" />
                </Button>
            </div>
            <div
                ref={panelRef}
                id={panelId}
                inert={!open}
                onTransitionEnd={(e) => {
                    if (open && e.target === e.currentTarget) reveal();
                }}
                className={cn(
                    // The gutter keeps input focus rings clear of the clipped edge.
                    '-mx-1 grid transition-[grid-template-rows,opacity] duration-200 ease-out motion-reduce:transition-none',
                    open ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0',
                )}
            >
                <div className="min-h-0 overflow-hidden">
                    <div className="px-1 pt-4 pb-1">
                        {/* A new key per attempt re-masks any field that was left visible. */}
                        <PasswordFields key={attempt} password={password} onCancel={toggle} />
                    </div>
                </div>
            </div>
        </section>
    );
}

export function DiscardButton({ onClick, disabled }: { onClick: () => void; disabled: boolean }) {
    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-8"
            aria-label="Discard changes"
            title="Discard changes"
            onClick={onClick}
            disabled={disabled}
        >
            <RotateCcw className="size-3.5" />
        </Button>
    );
}

export function Field({
    label,
    htmlFor,
    hint,
    error,
    children,
}: {
    label: string;
    htmlFor: string;
    hint?: string;
    error?: string;
    children: ReactNode;
}) {
    return (
        <div className="space-y-1.5">
            <label htmlFor={htmlFor} className="block text-[13px] leading-5 font-medium text-foreground">
                {label}
            </label>
            {children}
            {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
            <FieldError message={error} />
        </div>
    );
}

export function FieldError({ message }: { message?: string }) {
    return message ? <p className="text-xs text-destructive">{message}</p> : null;
}

export function AvatarPicker({
    avatarValue,
    savedValue,
    onChange,
}: {
    avatarValue: string;
    /** What the Reset action returns to. */
    savedValue: string;
    onChange: (value: string) => void;
}) {
    const colorInputRef = useRef<HTMLInputElement>(null);
    const fileInputRef = useRef<HTMLInputElement>(null);
    const uploadHintId = useId();

    const handleImageFileUpload = (e: ChangeEvent<HTMLInputElement>) => {
        const file = e.target.files?.[0];
        // Lets the same file be picked again after a reset.
        e.target.value = '';
        if (!file) return;
        if (file.size > 2 * 1024 * 1024) {
            toast.error('Image size must be less than 2MB');
            return;
        }
        void readAvatarImage(file).then(
            (image) => {
                onChange(image);
                toast.success('Avatar image loaded');
            },
            () => toast.error('Could not read that image'),
        );
    };

    const swatch =
        'flex size-10 cursor-pointer items-center justify-center overflow-hidden rounded-full bg-muted text-muted-foreground ring-offset-2 ring-offset-card outline-none transition duration-150 hover:scale-105 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring motion-reduce:transform-none motion-reduce:transition-none';
    const selected = 'ring-2 ring-primary focus-visible:ring-primary';
    const isColor = isSolidColorAvatar(avatarValue);

    return (
        <div className="w-80 max-w-full overflow-hidden rounded-xl border border-border/70 bg-card">
            <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
                aria-label="Avatar image file"
                className="hidden"
                onChange={handleImageFileUpload}
            />
            <div
                role="group"
                aria-label="Avatar options"
                className="grid grid-cols-5 justify-items-center gap-y-3.5 px-3 py-4"
            >
                <button
                    type="button"
                    onClick={() => onChange('')}
                    aria-label="Use default user icon"
                    title="Default"
                    aria-pressed={!avatarValue}
                    className={cn(swatch, !avatarValue && selected)}
                >
                    <UserIcon className="size-4" />
                </button>

                {PRESET_AVATARS.map((url, index) => (
                    <button
                        key={url}
                        type="button"
                        onClick={() => onChange(url)}
                        aria-label={`Preset avatar ${index + 1}`}
                        aria-pressed={avatarValue === url}
                        className={cn(swatch, avatarValue === url && selected)}
                    >
                        <img src={url} alt="" className="size-full object-cover" />
                    </button>
                ))}

                <span className="relative size-10">
                    <button
                        type="button"
                        onClick={() => colorInputRef.current?.click()}
                        aria-label="Pick color"
                        title="Pick a color"
                        aria-pressed={isColor}
                        className={cn(swatch, isColor && selected)}
                        style={{ backgroundColor: isColor ? avatarValue : undefined }}
                    >
                        {!isColor && <Palette className="size-4" />}
                    </button>
                    <input
                        ref={colorInputRef}
                        type="color"
                        tabIndex={-1}
                        aria-hidden
                        className="pointer-events-none absolute inset-0 size-full opacity-0"
                        value={isColor ? avatarValue : '#3b82f6'}
                        onChange={(e) => onChange(e.target.value)}
                    />
                </span>
            </div>
            <div className="flex h-11 items-center gap-2 border-t border-border/60 bg-muted/30 px-2">
                <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    className="size-8 text-muted-foreground"
                    aria-label="Upload image"
                    title="Upload image"
                    aria-describedby={uploadHintId}
                    onClick={() => fileInputRef.current?.click()}
                >
                    <Upload className="size-4" />
                </Button>
                <p id={uploadHintId} className="mr-auto text-xs text-muted-foreground">
                    Any image, max 2 MB
                </p>
                {avatarValue !== savedValue && (
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        className="size-8 text-muted-foreground"
                        aria-label="Reset avatar"
                        title="Reset avatar"
                        onClick={() => onChange(savedValue)}
                    >
                        <RotateCcw className="size-3.5" />
                    </Button>
                )}
            </div>
        </div>
    );
}
