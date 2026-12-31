import { Link } from '@inertiajs/react';
import { ChevronRight, Pencil } from 'lucide-react';
import { useId, useState } from 'react';
import { cn } from '../../lib/utils';
import { UserAvatar } from '../shared/UserAvatar';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import {
    type AccountUser,
    AvatarPicker,
    DiscardButton,
    Field,
    FieldError,
    PasswordRow,
    usePasswordForm,
    useProfileForm,
} from './AccountForms';
import { formatDate } from './formatDate';

export function AccountSheet({
    user,
    open,
    onOpenChange,
}: {
    user: AccountUser;
    open: boolean;
    onOpenChange: (open: boolean) => void;
}) {
    return (
        <Sheet open={open} onOpenChange={onOpenChange}>
            <SheetContent
                side="right"
                className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px] sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]"
            >
                <AccountPanel user={user} onClose={() => onOpenChange(false)} />
            </SheetContent>
        </Sheet>
    );
}

function AccountPanel({ user, onClose }: { user: AccountUser; onClose: () => void }) {
    const { form, submit, discard } = useProfileForm(user);
    const [passwordOpen, setPasswordOpen] = useState(false);
    const password = usePasswordForm(() => setPasswordOpen(false));
    const [pickerOpen, setPickerOpen] = useState(false);
    const profileFormId = useId();
    const pickerId = useId();
    const nameId = useId();
    const emailId = useId();

    return (
        <>
            <SheetHeader className="shrink-0 border-b-0 px-4 pt-5 pr-14 pb-2 sm:px-6 sm:pr-14">
                <SheetTitle>Account</SheetTitle>
                <SheetDescription className="text-xs">Your profile and sign-in password.</SheetDescription>
            </SheetHeader>

            <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pt-3 pb-5 sm:px-6">
                <div className="flex flex-col items-center pt-2 pb-1 text-center">
                    <button
                        type="button"
                        onClick={() => setPickerOpen(!pickerOpen)}
                        aria-label="Change avatar"
                        title="Change avatar"
                        aria-expanded={pickerOpen}
                        aria-controls={pickerId}
                        className="group relative cursor-pointer rounded-full ring-offset-2 ring-offset-card outline-none focus-visible:ring-2 focus-visible:ring-ring [&>:first-child]:size-20 [&>:first-child>svg]:size-8"
                    >
                        <UserAvatar avatar={form.data.avatar} size="xl" />
                        <span className="absolute right-0 bottom-0 flex size-6 items-center justify-center rounded-full bg-muted-solid text-muted-foreground ring-2 ring-card transition-colors group-hover:text-foreground group-aria-expanded:bg-primary group-aria-expanded:text-primary-foreground">
                            <Pencil className="size-3" />
                        </span>
                    </button>
                    <p className="mt-3 w-full truncate text-lg leading-6 font-semibold tracking-[-0.01em] text-foreground">
                        {form.data.name.trim() || 'Unnamed'}
                    </p>
                    <p className="w-full truncate text-[13px] leading-5 text-muted-foreground">{user.email}</p>
                    {user.created_at && (
                        <p className="mt-1 text-xs text-muted-foreground/80">
                            Member since {formatDate(user.created_at)}
                        </p>
                    )}
                    <div
                        id={pickerId}
                        inert={!pickerOpen}
                        className={cn(
                            'grid transition-[grid-template-rows,opacity] duration-200 ease-out motion-reduce:transition-none',
                            pickerOpen ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0',
                        )}
                    >
                        <div className="min-h-0 overflow-hidden">
                            {/* Padding keeps the selected swatch's ring clear of the clipped edge. */}
                            <div className="px-1.5 pt-5 pb-1.5">
                                <AvatarPicker
                                    avatarValue={form.data.avatar}
                                    savedValue={user.avatar_url ?? ''}
                                    onChange={(val) => form.setData('avatar', val)}
                                />
                            </div>
                        </div>
                    </div>
                    <FieldError message={form.errors.avatar} />
                </div>

                <form id={profileFormId} onSubmit={submit} className="space-y-4">
                    <Field label="Full name" htmlFor={nameId} error={form.errors.name}>
                        <Input
                            id={nameId}
                            required
                            autoComplete="name"
                            value={form.data.name}
                            onChange={(e) => form.setData('name', e.target.value)}
                        />
                    </Field>
                    <Field
                        label="Email"
                        htmlFor={emailId}
                        hint="You sign in with this address."
                        error={form.errors.email}
                    >
                        <Input
                            id={emailId}
                            type="email"
                            required
                            autoComplete="email"
                            value={form.data.email}
                            onChange={(e) => form.setData('email', e.target.value)}
                        />
                    </Field>
                </form>

                <div className="mt-2 border-t border-border/60 pt-4">
                    <PasswordRow password={password} open={passwordOpen} onOpenChange={setPasswordOpen} />
                </div>

                <Link
                    href="/settings/two-factor"
                    onClick={onClose}
                    className="group flex items-center gap-4 border-t border-border/60 pt-4"
                >
                    <span className="min-w-0 flex-1">
                        <span className="block text-[13px] leading-5 font-medium text-foreground">
                            Two-factor authentication
                        </span>
                        <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
                            <span
                                aria-hidden
                                className={cn(
                                    'size-1.5 rounded-full',
                                    user.two_factor_enabled ? 'bg-success-solid' : 'bg-muted-foreground/50',
                                )}
                            />
                            {user.two_factor_enabled ? 'Enabled' : 'Disabled'}
                        </span>
                    </span>
                    <span className="flex size-8 items-center justify-center text-muted-foreground group-hover:text-foreground">
                        <ChevronRight className="size-3.5" />
                    </span>
                </Link>
            </div>

            {form.isDirty && (
                <SheetFooter className="shrink-0 animate-in gap-2 rounded-b-[14px] px-4 py-3 sm:px-6 duration-200 fade-in-0 motion-reduce:animate-none">
                    <span role="status" className="mr-auto flex items-center gap-2 text-xs text-muted-foreground">
                        <span aria-hidden className="size-1.5 rounded-full bg-warning" />
                        Unsaved profile changes
                    </span>
                    <DiscardButton onClick={discard} disabled={form.processing} />
                    <Button type="submit" form={profileFormId} size="sm" disabled={form.processing}>
                        {form.processing ? 'Saving…' : 'Save changes'}
                    </Button>
                </SheetFooter>
            )}
        </>
    );
}
