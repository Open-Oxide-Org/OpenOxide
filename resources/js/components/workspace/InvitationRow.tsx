import { router } from '@inertiajs/react';
import { Check, Link2, Mail, RotateCw, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { fullDate } from '../../lib/deployment-format';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import type { WorkspaceInvitationView } from '../../types/workspace';
import { DotLabel } from '../servers/swarmShared';
import { CellTitle, RowAction, RowActions, Td, Tr } from '../ui/table';
import { MemberRole } from './MemberRole';

const inviteLink = (token: string) => `${window.location.origin}/invitations/${token}`;

function expiryOf(raw: string) {
    const ms = new Date(raw).getTime() - Date.now();
    if (Number.isNaN(ms)) return { label: raw, expired: false };
    if (ms <= 0) return { label: 'Expired', expired: true };
    const days = Math.floor(ms / 86_400_000);
    if (days >= 1) return { label: `in ${days} ${days === 1 ? 'day' : 'days'}`, expired: false };
    if (ms >= 3_600_000) return { label: `in ${Math.floor(ms / 3_600_000)} hr`, expired: false };
    return { label: `in ${Math.max(1, Math.floor(ms / 60_000))} min`, expired: false };
}

export function InvitationRow({
    invitation,
    canManage,
    onRevoke,
}: {
    invitation: WorkspaceInvitationView;
    canManage: boolean;
    onRevoke: () => void;
}) {
    const [copied, setCopied] = useState(false);
    const [renewing, setRenewing] = useState(false);
    const timer = useRef<number>(undefined);
    useEffect(() => () => window.clearTimeout(timer.current), []);
    const expiry = expiryOf(invitation.expires_at);

    const copy = async () => {
        if (!(await copyText(inviteLink(invitation.token)))) return void toast.error('Could not copy the link.');
        toast.success('Invitation link copied.');
        setCopied(true);
        window.clearTimeout(timer.current);
        timer.current = window.setTimeout(() => setCopied(false), 2000);
    };

    // Keeps the link and restarts the 7 days.
    const renew = () =>
        router.post(
            `/workspace-invitations/${invitation.id}/renewals`,
            {},
            {
                preserveScroll: true,
                onStart: () => setRenewing(true),
                onFinish: () => setRenewing(false),
                onError: (messages) => toast.error(Object.values(messages)[0]),
            },
        );

    return (
        <Tr>
            <Td>
                <CellTitle
                    icon={
                        <span
                            aria-hidden="true"
                            className="flex size-9 shrink-0 items-center justify-center rounded-full border border-dashed border-border text-muted-foreground"
                        >
                            <Mail className="size-4" />
                        </span>
                    }
                    title={<span title={invitation.email}>{invitation.email}</span>}
                    subtitle={
                        <span
                            className={cn(expiry.expired && 'text-destructive')}
                            title={fullDate(invitation.expires_at)}
                        >
                            {expiry.expired ? 'Link expired' : `Link expires ${expiry.label}`}
                        </span>
                    }
                />
            </Td>
            <Td>
                <MemberRole role={invitation.role} />
            </Td>
            <Td>
                <DotLabel tone={expiry.expired ? 'muted' : 'warning'}>
                    {expiry.expired ? 'Expired' : 'Pending'}
                </DotLabel>
            </Td>
            <Td className="px-2!">
                <RowActions>
                    <RowAction
                        label={expiry.expired ? 'Renew the invitation to use its link' : 'Copy link'}
                        aria-label={`Copy invitation link for ${invitation.email}`}
                        disabled={expiry.expired}
                        onClick={copy}
                    >
                        {copied ? <Check className="size-3.5 text-success" /> : <Link2 className="size-3.5" />}
                    </RowAction>
                    {canManage && (
                        <>
                            <RowAction
                                label="Renew for 7 days"
                                aria-label={`Renew invitation for ${invitation.email}`}
                                disabled={renewing}
                                onClick={renew}
                            >
                                <RotateCw className={cn('size-3.5', renewing && 'animate-spin')} />
                            </RowAction>
                            <RowAction
                                danger
                                label="Revoke invitation"
                                aria-label={`Revoke invitation for ${invitation.email}`}
                                onClick={onRevoke}
                            >
                                <Trash2 className="size-3.5" />
                            </RowAction>
                        </>
                    )}
                </RowActions>
            </Td>
        </Tr>
    );
}
