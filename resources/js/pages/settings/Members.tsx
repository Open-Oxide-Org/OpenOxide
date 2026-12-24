import { Head, router, usePage } from '@inertiajs/react';
import { useState } from 'react';
import { ConfirmDialog, HeaderCreate, SectionHeader } from '../../components/ListKit';
import { InviteMemberSheet } from '../../components/workspace/InviteMemberSheet';
import type { WorkspaceSharedProps } from '../../components/workspace/settings-shared';
import { type StatusFilter, WorkspaceMembers } from '../../components/workspace/WorkspaceMembers';
import {
    canManageWorkspace,
    type WorkspaceInvitationView,
    type WorkspaceMemberView,
    type WorkspaceSettingsData,
} from '../../types/workspace';

export default function Members({ workspaceSettings }: { workspaceSettings: WorkspaceSettingsData }) {
    const { user, workspaces } = usePage<WorkspaceSharedProps>().props.auth;
    const { active } = workspaces;
    const manager = canManageWorkspace(active.role);
    const [inviting, setInviting] = useState(false);
    const [status, setStatus] = useState<StatusFilter>('all');
    const [revoking, setRevoking] = useState<WorkspaceInvitationView | null>(null);
    const [removing, setRemoving] = useState<WorkspaceMemberView | null>(null);

    return (
        <>
            <Head title="Members" />
            <SectionHeader
                title="Members"
                description="People with access to this workspace and their roles."
                action={manager && <HeaderCreate label="New member" onClick={() => setInviting(true)} />}
            />
            <WorkspaceMembers
                members={workspaceSettings.members}
                invitations={workspaceSettings.invitations}
                status={status}
                onStatusChange={setStatus}
                manager={manager}
                owner={active.role === 'owner'}
                selfId={user.id}
                onRemove={setRemoving}
                onRevoke={setRevoking}
            />
            {/* A new link is copied from its pending row, and a new user is already active, so show those. */}
            <InviteMemberSheet
                open={inviting}
                onClose={() => setInviting(false)}
                onAdded={(method) => setStatus(method === 'invitation' ? 'pending' : 'active')}
                mailProviders={workspaceSettings.mail_providers}
                canGrantAdmin={active.role === 'owner'}
            />
            <ConfirmDialog
                open={!!removing}
                onClose={() => setRemoving(null)}
                onConfirm={() => {
                    if (removing)
                        router.delete(`/workspace-members/${removing.id}`, {
                            preserveScroll: true,
                            onFinish: () => setRemoving(null),
                        });
                }}
                title="Remove member"
                description={`${removing?.name} will lose access to this workspace.`}
                confirmLabel="Remove"
            />
            <ConfirmDialog
                open={!!revoking}
                onClose={() => setRevoking(null)}
                onConfirm={() => {
                    if (revoking)
                        router.delete(`/workspace-invitations/${revoking.id}`, {
                            preserveScroll: true,
                            onFinish: () => setRevoking(null),
                        });
                }}
                title="Revoke invitation"
                description={`The link sent to ${revoking?.email} will stop working.`}
                confirmLabel="Revoke"
            />
        </>
    );
}
