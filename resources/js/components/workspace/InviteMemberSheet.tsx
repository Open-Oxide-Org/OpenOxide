import { Link, useForm } from '@inertiajs/react';
import { type FormEvent, useId } from 'react';
import { cn } from '../../lib/utils';
import type { MailProviderOption } from '../../types/workspace';
import { Field, PasswordInput } from '../account/AccountForms';
import { SegmentedField } from '../services/swarm/fields';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SearchSelect } from '../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../ui/sheet';
import { ROLE_OPTIONS } from './settings-shared';

export type JoinMethod = 'invitation' | 'account';

const METHODS: { value: JoinMethod; label: string; hint: string }[] = [
    {
        value: 'invitation',
        label: 'Invitation link',
        hint: 'They join from a link for this address only. It expires in 7 days.',
    },
    {
        value: 'account',
        label: 'Email and password',
        hint: 'Creates their account now, with the password you set.',
    },
];

const NO_EMAIL = 'none';

/** Fields that belong to one method fade in as the highlight slides to it. */
const EASE_IN =
    'transition-[opacity,translate] duration-200 ease-out motion-reduce:transition-none starting:translate-y-1 starting:opacity-0';

const EMPTY = {
    method: 'invitation' as JoinMethod,
    email: '',
    role: 'member',
    // Empty until chosen, so the default provider applies.
    mail_provider: '',
    password: '',
    password_confirmation: '',
};

export function InviteMemberSheet({
    open,
    onClose,
    onAdded,
    canGrantAdmin,
    mailProviders,
}: {
    open: boolean;
    onClose: () => void;
    onAdded: (method: JoinMethod) => void;
    canGrantAdmin: boolean;
    mailProviders: MailProviderOption[];
}) {
    const id = useId();
    const { data, setData, post, transform, processing, reset, errors, clearErrors } = useForm(EMPTY);
    // Named for the server's field, which the form itself does not hold.
    const providerError = (errors as Record<string, string | undefined>).mail_provider_id;
    const roles = canGrantAdmin ? ROLE_OPTIONS : ROLE_OPTIONS.slice(0, 1);
    const inviting = data.method === 'invitation';
    const defaultProvider = mailProviders.find((provider) => provider.is_default);
    const mailProvider = data.mail_provider || String(defaultProvider?.id ?? NO_EMAIL);
    const emailing = inviting && mailProvider !== NO_EMAIL;
    const filled = !!data.email.trim() && (inviting || (!!data.password && !!data.password_confirmation));

    const close = () => {
        reset();
        clearErrors();
        onClose();
    };

    const submit = (event: FormEvent) => {
        event.preventDefault();
        if (processing || !filled) return;
        const { method, email, role, password, password_confirmation } = data;
        transform(() =>
            method === 'invitation'
                ? { email, role, mail_provider_id: emailing ? Number(mailProvider) : null }
                : { email, role, password, password_confirmation },
        );
        post(method === 'invitation' ? '/workspace-invitations' : '/workspace-accounts', {
            preserveScroll: true,
            onSuccess: () => {
                close();
                onAdded(method);
            },
        });
    };

    const action = inviting
        ? emailing
            ? { idle: 'Send invitation', busy: 'Sending…' }
            : { idle: 'Create invitation', busy: 'Creating…' }
        : { idle: 'Create user', busy: 'Creating…' };

    return (
        <Sheet open={open} onOpenChange={(next) => !next && close()}>
            <SheetContent className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px]">
                <SheetHeader className="px-4 py-5 pr-14 sm:px-6 sm:pr-14">
                    <SheetTitle>New member</SheetTitle>
                    <SheetDescription className="text-xs">Add someone to this workspace.</SheetDescription>
                </SheetHeader>
                <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
                    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 py-5 sm:px-6">
                        <SegmentedField
                            label="How they join"
                            value={data.method}
                            options={METHODS}
                            onChange={(method) => {
                                clearErrors();
                                if (method) setData('method', method);
                            }}
                        />
                        <Field label="Email" htmlFor={id} error={errors.email}>
                            <Input
                                id={id}
                                type="email"
                                required
                                autoFocus
                                autoComplete="off"
                                placeholder="teammate@example.com"
                                aria-invalid={!!errors.email}
                                value={data.email}
                                onChange={(event) => setData('email', event.target.value)}
                            />
                        </Field>
                        <Field label="Role" htmlFor={`${id}-role`} error={errors.role}>
                            <SearchSelect
                                id={`${id}-role`}
                                aria-label="Role"
                                options={roles}
                                value={data.role}
                                onValueChange={(role) => setData('role', role)}
                                disabled={roles.length === 1}
                            />
                        </Field>
                        {inviting ? (
                            <div key="invitation" className={EASE_IN}>
                                {mailProviders.length > 0 ? (
                                    <Field
                                        label="Send by email"
                                        htmlFor={`${id}-mail`}
                                        hint="The link also stays in the members list to copy."
                                        error={providerError}
                                    >
                                        <SearchSelect
                                            id={`${id}-mail`}
                                            aria-label="Mail provider"
                                            searchable
                                            searchPlaceholder="Search mail providers…"
                                            options={[
                                                {
                                                    value: NO_EMAIL,
                                                    label: 'Don’t email',
                                                    detail: 'Share the link yourself',
                                                },
                                                ...mailProviders.map((provider) => ({
                                                    value: String(provider.id),
                                                    label: provider.name,
                                                    detail: provider.from_address,
                                                })),
                                            ]}
                                            value={mailProvider}
                                            onValueChange={(value) => setData('mail_provider', value)}
                                        />
                                    </Field>
                                ) : (
                                    <p className="text-xs text-muted-foreground">
                                        Copy the link from the members list and share it. To send it by email,{' '}
                                        <Link
                                            href="/mail-providers"
                                            className="text-foreground underline underline-offset-2 hover:no-underline"
                                        >
                                            add a mail provider
                                        </Link>
                                        .
                                    </p>
                                )}
                            </div>
                        ) : (
                            <div key="account" className={cn('flex flex-col gap-4', EASE_IN)}>
                                <Field
                                    label="Password"
                                    htmlFor={`${id}-password`}
                                    hint="At least 8 characters. Share it with them yourself; it is not emailed."
                                    error={errors.password}
                                >
                                    <PasswordInput
                                        id={`${id}-password`}
                                        label="Password"
                                        minLength={8}
                                        autoComplete="new-password"
                                        aria-invalid={!!errors.password}
                                        value={data.password}
                                        onChange={(event) => setData('password', event.target.value)}
                                    />
                                </Field>
                                <Field
                                    label="Confirm password"
                                    htmlFor={`${id}-confirmation`}
                                    error={errors.password_confirmation}
                                >
                                    <PasswordInput
                                        id={`${id}-confirmation`}
                                        label="Confirm password"
                                        autoComplete="new-password"
                                        aria-invalid={!!errors.password_confirmation}
                                        value={data.password_confirmation}
                                        onChange={(event) => setData('password_confirmation', event.target.value)}
                                    />
                                </Field>
                            </div>
                        )}
                    </div>
                    <SheetFooter className="px-4 py-3 sm:px-6">
                        <Button type="submit" size="sm" disabled={processing || !filled}>
                            {processing ? action.busy : action.idle}
                        </Button>
                    </SheetFooter>
                </form>
            </SheetContent>
        </Sheet>
    );
}
