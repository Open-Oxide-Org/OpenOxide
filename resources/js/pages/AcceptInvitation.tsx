import { Head, Link, router, useForm } from '@inertiajs/react';
import { type FormEvent, type ReactNode, useState } from 'react';
import { AuthField, AuthInput, PasswordField, SubmitButton } from '../components/AuthFields';
import { AuthLayout } from '../components/AuthLayout';
import { WorkspaceRoleBadge } from '../components/workspace/WorkspaceBadge';
import { fullDate } from '../lib/deployment-format';
import type { WorkspaceRole } from '../types/workspace';

interface Invitation {
    token: string;
    workspace_name: string;
    role: WorkspaceRole;
    email: string;
    inviter: string | null;
    expires_at: string;
    step: 'accept' | 'switch_account' | 'sign_in' | 'create_account';
}

function Detail({ label, children }: { label: string; children: ReactNode }) {
    return (
        <div className="flex items-center justify-between gap-4 px-3.5 py-2.5">
            <dt className="shrink-0 text-xs text-muted-foreground">{label}</dt>
            <dd className="min-w-0 truncate text-[13px] text-foreground">{children}</dd>
        </div>
    );
}

function LockedEmail({ email, error }: { email: string; error?: string }) {
    return (
        <AuthField id="email" label="Email address" hint="Set by the invitation." error={error}>
            <AuthInput id="email" type="email" autoComplete="username" value={email} error={error} readOnly />
        </AuthField>
    );
}

function AcceptForm({ url }: { url: string }) {
    const { post, processing } = useForm({});
    const submit = (event: FormEvent) => {
        event.preventDefault();
        post(url);
    };

    return (
        <form onSubmit={submit} className="space-y-3">
            <SubmitButton processing={processing} idle="Accept invitation" busy="Joining..." />
            <Link href="/overview" className="block text-center text-xs text-muted-foreground hover:text-foreground">
                Not now
            </Link>
        </form>
    );
}

function SwitchAccount({ url, email }: { url: string; email: string }) {
    const [leaving, setLeaving] = useState(false);
    const submit = (event: FormEvent) => {
        event.preventDefault();
        router.delete(`${url}/session`, {
            onStart: () => setLeaving(true),
            onFinish: () => setLeaving(false),
        });
    };

    return (
        <form onSubmit={submit} className="space-y-4">
            <p role="status" className="text-[13px] leading-5 text-muted-foreground">
                You are signed in with a different account. Sign out, then continue as{' '}
                <span className="font-medium break-all text-foreground">{email}</span> to join.
            </p>
            <SubmitButton processing={leaving} idle="Sign out and continue" busy="Signing out..." />
            <Link href="/overview" className="block text-center text-xs text-muted-foreground hover:text-foreground">
                Stay signed in
            </Link>
        </form>
    );
}

function SignInForm({ url, email }: { url: string; email: string }) {
    const { data, setData, post, processing, errors } = useForm({ password: '' });
    // A failed sign-in is reported on the email, which this form does not send.
    const { email: rejected } = errors as { email?: string };
    const submit = (event: FormEvent) => {
        event.preventDefault();
        post(`${url}/session`);
    };

    return (
        <form onSubmit={submit} className="space-y-3.5">
            <LockedEmail email={email} />
            <PasswordField
                id="password"
                label="Password"
                autoComplete="current-password"
                value={data.password}
                onChange={(event) => setData('password', event.target.value)}
                placeholder="••••••••"
                error={errors.password ?? rejected}
                required
                autoFocus
            />
            <Link
                href="/forgot-password"
                className="block text-right text-xs text-muted-foreground hover:text-foreground"
            >
                Forgot password?
            </Link>
            <SubmitButton processing={processing} idle="Sign in to accept" busy="Signing in..." />
        </form>
    );
}

function CreateAccountForm({ url, email }: { url: string; email: string }) {
    const { data, setData, post, processing, errors } = useForm({
        name: '',
        email,
        password: '',
        password_confirmation: '',
    });
    const submit = (event: FormEvent) => {
        event.preventDefault();
        post(`${url}/account`);
    };

    return (
        <form onSubmit={submit} className="space-y-3.5">
            <LockedEmail email={email} error={errors.email} />
            <AuthField id="name" label="Name" error={errors.name}>
                <AuthInput
                    id="name"
                    type="text"
                    autoComplete="name"
                    value={data.name}
                    onChange={(event) => setData('name', event.target.value)}
                    placeholder="Alex Rivera"
                    error={errors.name}
                    required
                    autoFocus
                />
            </AuthField>
            <PasswordField
                id="password"
                label="Password"
                autoComplete="new-password"
                value={data.password}
                onChange={(event) => setData('password', event.target.value)}
                placeholder="At least 8 characters"
                error={errors.password}
                required
            />
            <PasswordField
                id="password_confirmation"
                label="Confirm password"
                autoComplete="new-password"
                value={data.password_confirmation}
                onChange={(event) => setData('password_confirmation', event.target.value)}
                placeholder="Repeat your password"
                error={errors.password_confirmation}
                required
            />
            <SubmitButton processing={processing} idle="Create account & join" busy="Creating account..." />
        </form>
    );
}

export default function AcceptInvitation({ invitation }: { invitation: Invitation }) {
    const { email, step } = invitation;
    const url = `/invitations/${invitation.token}`;

    return (
        <>
            <Head title={`Join ${invitation.workspace_name}`} />
            <AuthLayout
                title={`Join ${invitation.workspace_name}`}
                subtitle={
                    invitation.inviter
                        ? `${invitation.inviter} invited you to this workspace.`
                        : 'You were invited to this workspace.'
                }
            >
                <div className="space-y-6">
                    <dl className="divide-y divide-border/60 rounded-lg border border-border bg-card">
                        <Detail label="Workspace">{invitation.workspace_name}</Detail>
                        <Detail label="Role">
                            <WorkspaceRoleBadge role={invitation.role} />
                        </Detail>
                        <Detail label="Invited email">
                            <span title={email}>{email}</span>
                        </Detail>
                        <Detail label="Expires">{fullDate(invitation.expires_at)}</Detail>
                    </dl>
                    {step === 'accept' && <AcceptForm url={url} />}
                    {step === 'switch_account' && <SwitchAccount url={url} email={email} />}
                    {step === 'sign_in' && <SignInForm url={url} email={email} />}
                    {step === 'create_account' && <CreateAccountForm url={url} email={email} />}
                </div>
            </AuthLayout>
        </>
    );
}
