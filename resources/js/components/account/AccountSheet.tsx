import { ActiveSessions } from './ActiveSessions';
import { ApiTokens } from './ApiTokens';
import { Pencil } from 'lucide-react';
import { type CSSProperties, type ReactNode, useId, useState } from 'react';
import { UserAvatar } from '../shared/UserAvatar';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { TabBar } from '../ui/tab-bar';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import {
    type AccountUser,
    AvatarPicker,
    FieldError,
    formatDate,
    PasswordFields,
    usePasswordForm,
    useProfileForm,
} from './AccountForms';

type TabId = 'profile' | 'security' | 'tokens';

const TABS: { id: TabId; label: string }[] = [
    { id: 'profile', label: 'Profile' },
    { id: 'security', label: 'Security' },
    { id: 'tokens', label: 'API tokens' },
];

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
                className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[620px] sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]"
            >
                <AccountPanel user={user} />
            </SheetContent>
        </Sheet>
    );
}

function AccountPanel({ user }: { user: AccountUser }) {
    const { form, submit, discard } = useProfileForm(user);
    const password = usePasswordForm();
    const [tab, setTab] = useState<TabId>('profile');
    const [shift, setShift] = useState(0);
    const [pickerOpen, setPickerOpen] = useState(false);
    const profileFormId = useId();
    const pickerId = useId();
    const nameId = useId();
    const emailId = useId();

    const select = (id: TabId) => {
        setShift(Math.sign(TABS.findIndex((t) => t.id === id) - TABS.findIndex((t) => t.id === tab)));
        setTab(id);
    };

    return (
        <>
            <SheetHeader className="flex-row items-center gap-3 border-b-0 px-6 pt-5 pb-3 pr-14">
                <UserAvatar avatar={form.data.avatar} size="md" />
                <div className="min-w-0">
                    <SheetTitle className="truncate leading-tight">{form.data.name.trim() || 'Unnamed'}</SheetTitle>
                    <SheetDescription className="mt-1 truncate text-xs">{user.email}</SheetDescription>
                </div>
            </SheetHeader>

            <div className="shrink-0 border-b border-border px-6 pt-1 pb-3">
                <TabBar tabs={TABS} current={tab} onSelect={select} />
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto px-6 py-6">
                <div
                    key={tab}
                    className="tab-panel-in flex flex-col gap-6"
                    style={{ '--tab-shift': `${shift * 10}px` } as CSSProperties}
                >
                    {tab === 'profile' && (
                        <>
                            <div className="flex items-center gap-5">
                                <button
                                    type="button"
                                    onClick={() => setPickerOpen(!pickerOpen)}
                                    aria-label="Change avatar"
                                    aria-expanded={pickerOpen}
                                    aria-controls={pickerId}
                                    className="relative shrink-0 cursor-pointer rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
                                >
                                    <UserAvatar avatar={form.data.avatar} size="xl" />
                                    <span className="absolute -right-0.5 -bottom-0.5 flex size-6 items-center justify-center rounded-full border border-border bg-card text-muted-foreground">
                                        <Pencil className="size-3" />
                                    </span>
                                </button>
                                <div className="min-w-0">
                                    <p className="text-[13px] font-semibold text-foreground">Photo</p>
                                    <p className="mt-0.5 text-xs text-muted-foreground">
                                        Owner{user.created_at && ` · Member since ${formatDate(user.created_at)}`}
                                    </p>
                                </div>
                            </div>
                            <div id={pickerId} hidden={!pickerOpen} className="rounded-xl border bg-card p-4 shadow-sm">
                                <AvatarPicker
                                    avatarValue={form.data.avatar}
                                    onChange={(val) => form.setData('avatar', val)}
                                />
                            </div>
                            <FieldError message={form.errors.avatar} />

                            <form
                                id={profileFormId}
                                onSubmit={submit}
                                className="grid gap-4 rounded-xl border bg-card p-4 shadow-sm sm:grid-cols-2"
                            >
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
                        </>
                    )}

                    {tab === 'security' && (
                        <>
                            <div>
                                <div className="flex items-center justify-between gap-3 rounded-xl border bg-card p-4 shadow-sm">
                                    <div className="min-w-0">
                                        <p className="text-[13px] font-medium text-foreground">Password</p>
                                        <p className="mt-0.5 text-xs text-muted-foreground">
                                            Use one you don’t use anywhere else.
                                        </p>
                                    </div>
                                    <Button
                                        ref={password.toggleRef}
                                        type="button"
                                        variant="outline"
                                        size="sm"
                                        aria-expanded={password.open}
                                        aria-controls={password.formId}
                                        aria-disabled={password.form.processing}
                                        onClick={password.toggle}
                                    >
                                        {password.open ? 'Cancel' : 'Change'}
                                    </Button>
                                </div>
                                <form
                                    id={password.formId}
                                    hidden={!password.open}
                                    onSubmit={password.submit}
                                    className="mt-3 rounded-xl border bg-card p-4 shadow-sm"
                                >
                                    <div className="space-y-4">
                                        <PasswordFields form={password.form} />
                                        <Button
                                            type="submit"
                                            size="sm"
                                            className="w-full"
                                            disabled={password.form.processing}
                                        >
                                            {password.form.processing ? 'Updating…' : 'Update password'}
                                        </Button>
                                    </div>
                                </form>
                            </div>
                            <ActiveSessions />
                        </>
                    )}

                    {tab === 'tokens' && <ApiTokens />}
                </div>
            </div>

            {form.isDirty && (
                <SheetFooter className="shrink-0 animate-in gap-2 rounded-b-[14px] px-6 py-3 duration-200 fade-in-0">
                    <span className="mr-auto text-xs text-muted-foreground">Unsaved profile changes</span>
                    <Button type="button" variant="ghost" size="sm" onClick={discard} disabled={form.processing}>
                        Discard
                    </Button>
                    <Button type="submit" form={profileFormId} size="sm" disabled={form.processing}>
                        {form.processing ? 'Saving…' : 'Save changes'}
                    </Button>
                </SheetFooter>
            )}
        </>
    );
}

function Field({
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
            <label htmlFor={htmlFor} className="block text-xs font-semibold text-foreground">
                {label}
            </label>
            {children}
            {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
            <FieldError message={error} />
        </div>
    );
}
