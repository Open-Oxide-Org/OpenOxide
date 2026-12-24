import { Head, Link } from '@inertiajs/react';
import { AuthLayout } from '../components/AuthLayout';
import { buttonVariants } from '../components/ui/button';

type ClosedReason = 'invalid' | 'accepted' | 'revoked' | 'expired';

const CLOSED: Record<ClosedReason, { title: string; hint: string }> = {
    invalid: { title: 'Invitation not found', hint: 'Check that you copied the whole link.' },
    accepted: { title: 'Invitation already accepted', hint: 'Sign in to open the workspace.' },
    revoked: { title: 'Invitation revoked', hint: 'Ask the person who invited you for a new link.' },
    expired: { title: 'Invitation expired', hint: 'Ask the person who invited you to renew it.' },
};

export default function InvitationClosed({ reason }: { reason: ClosedReason }) {
    const { title, hint } = CLOSED[reason];

    return (
        <>
            <Head title={title} />
            <AuthLayout title={title} subtitle={hint}>
                <Link href="/" className={buttonVariants({ variant: 'outline', className: 'w-full' })}>
                    Go to OpenOxide
                </Link>
            </AuthLayout>
        </>
    );
}
