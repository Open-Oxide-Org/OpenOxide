import { router, usePage } from '@inertiajs/react';
import { Layers, Trash2, Users } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import {
    ROLE_LABEL,
    type WorkspaceInvitationView,
    type WorkspaceMemberView,
    type WorkspaceRole,
} from '../../types/workspace';
import { FilterMenu, ListRegion, Toolbar, ToolbarSearch } from '../ListKit';
import { DotLabel } from '../servers/swarmShared';
import { StatusDot } from '../shared/OptionIcons';
import { UserAvatar } from '../shared/UserAvatar';
import {
    CellTitle,
    DataTable,
    PaginationFooter,
    RowAction,
    RowActions,
    TableEmpty,
    Td,
    Th,
    Tr,
    usePagination,
} from '../ui/table';
import { InvitationRow } from './InvitationRow';
import { MemberRole, MemberRoleSelect, ROLE_ICON } from './MemberRole';
import type { WorkspaceSharedProps } from './settings-shared';

type RoleFilter = WorkspaceRole | 'all';

const ROLE_FILTERS: { value: RoleFilter; label: string; icon: ReactNode }[] = [
    { value: 'all', label: 'All roles', icon: <Users className="size-3.5" /> },
    { value: 'owner', label: ROLE_LABEL.owner, icon: ROLE_ICON.owner },
    { value: 'admin', label: ROLE_LABEL.admin, icon: ROLE_ICON.admin },
    { value: 'member', label: ROLE_LABEL.member, icon: ROLE_ICON.member },
];

export type StatusFilter = 'all' | 'active' | 'pending';

const STATUS_FILTERS: { value: StatusFilter; label: string; icon: ReactNode }[] = [
    { value: 'all', label: 'All statuses', icon: <Layers className="size-3.5" /> },
    { value: 'active', label: 'Active', icon: <StatusDot tone="success" /> },
    { value: 'pending', label: 'Pending', icon: <StatusDot tone="warning" /> },
];

type Person =
    | { member: WorkspaceMemberView; invitation?: undefined }
    | { member?: undefined; invitation: WorkspaceInvitationView };

type SelfAvatarProps = { auth: { user: { avatar_url?: string | null } } };

function MemberAvatar({ name, avatar }: { name: string; avatar?: string | null }) {
    if (avatar) return <UserAvatar avatar={avatar} size="md" />;
    return (
        <span
            aria-hidden="true"
            className="flex size-9 shrink-0 items-center justify-center rounded-full bg-foreground/[0.05] text-[13px] leading-none font-medium text-foreground/80 ring-1 ring-border ring-inset"
        >
            {name.trim().charAt(0).toUpperCase() || '?'}
        </span>
    );
}

function MemberRow({
    member,
    avatar,
    isSelf,
    canChangeRole,
    canRemove,
    manager,
    onRemove,
}: {
    member: WorkspaceMemberView;
    avatar?: string | null;
    isSelf: boolean;
    canChangeRole: boolean;
    canRemove: boolean;
    manager: boolean;
    onRemove: () => void;
}) {
    const changeRole = (role: WorkspaceRole) =>
        router.patch(`/workspace-members/${member.id}`, { role }, { preserveScroll: true });

    return (
        <Tr>
            <Td>
                <CellTitle
                    icon={<MemberAvatar name={member.name} avatar={avatar} />}
                    title={<span title={member.name}>{member.name}</span>}
                    badge={isSelf && <span className="shrink-0 text-xs text-muted-foreground">(you)</span>}
                    subtitle={<span title={member.email}>{member.email}</span>}
                />
            </Td>
            <Td>
                {canChangeRole ? (
                    <MemberRoleSelect name={member.name} role={member.role} onChange={changeRole} />
                ) : (
                    <MemberRole role={member.role} />
                )}
            </Td>
            {manager && (
                <>
                    <Td>
                        <DotLabel tone="success">Active</DotLabel>
                    </Td>
                    <Td className="px-2!">
                        {canRemove && (
                            <RowActions>
                                <RowAction label={`Remove ${member.name}`} danger onClick={onRemove}>
                                    <Trash2 className="size-3.5" />
                                </RowAction>
                            </RowActions>
                        )}
                    </Td>
                </>
            )}
        </Tr>
    );
}

export function WorkspaceMembers({
    members,
    invitations,
    status,
    onStatusChange,
    manager,
    owner,
    selfId,
    onRemove,
    onRevoke,
}: {
    members: WorkspaceMemberView[];
    invitations: WorkspaceInvitationView[];
    status: StatusFilter;
    onStatusChange: (status: StatusFilter) => void;
    manager: boolean;
    owner: boolean;
    selfId: number;
    onRemove: (member: WorkspaceMemberView) => void;
    onRevoke: (invitation: WorkspaceInvitationView) => void;
}) {
    const { user } = usePage<WorkspaceSharedProps & SelfAvatarProps>().props.auth;
    const [query, setQuery] = useState('');
    const [role, setRole] = useState<RoleFilter>('all');
    const needle = query.trim().toLowerCase();
    const matches = (person: { role: WorkspaceRole; email: string; name?: string }) =>
        (role === 'all' || person.role === role) &&
        `${person.name ?? ''} ${person.email}`.toLowerCase().includes(needle);
    const people: Person[] = [
        ...(status === 'pending' ? [] : members.filter(matches).map((member) => ({ member }))),
        ...(status === 'active' ? [] : invitations.filter(matches).map((invitation) => ({ invitation }))),
    ];
    const pagination = usePagination(people, 'workspace-members');
    const canActOn = (member: WorkspaceMemberView) =>
        manager && member.role !== 'owner' && member.user_id !== selfId && (owner || member.role === 'member');
    const nonePending = status === 'pending' && invitations.length === 0;

    return (
        <>
            <Toolbar>
                <div className="flex min-w-48 flex-1 [&>label]:min-w-0">
                    <ToolbarSearch value={query} onChange={setQuery} placeholder="Search name or email" />
                </div>
                {manager && (
                    <FilterMenu title="Status" value={status} options={STATUS_FILTERS} onChange={onStatusChange} />
                )}
                <FilterMenu title="Role" value={role} options={ROLE_FILTERS} onChange={setRole} />
            </Toolbar>
            <ListRegion>
                {people.length === 0 ? (
                    <TableEmpty
                        title={nonePending ? 'No pending invitations' : 'No matching people'}
                        hint={
                            nonePending
                                ? 'People you invite stay here until they accept.'
                                : 'Try another search or change the filters.'
                        }
                    />
                ) : (
                    <DataTable
                        minWidth={manager ? 600 : 0}
                        footer={<PaginationFooter pagination={pagination} noun="person" plural="people" />}
                        head={
                            <>
                                <Th>Member</Th>
                                <Th width={136}>Role</Th>
                                {manager && (
                                    <>
                                        <Th width={110}>Status</Th>
                                        <Th width={106} className="px-2!">
                                            Actions
                                        </Th>
                                    </>
                                )}
                            </>
                        }
                    >
                        {pagination.paged.map(({ member, invitation }) =>
                            member ? (
                                <MemberRow
                                    key={`member-${member.id}`}
                                    member={member}
                                    avatar={member.user_id === selfId ? user.avatar_url : null}
                                    isSelf={member.user_id === selfId}
                                    canChangeRole={owner && canActOn(member)}
                                    canRemove={canActOn(member)}
                                    manager={manager}
                                    onRemove={() => onRemove(member)}
                                />
                            ) : (
                                <InvitationRow
                                    key={`invitation-${invitation.id}`}
                                    invitation={invitation}
                                    canManage={owner || invitation.role === 'member'}
                                    onRevoke={() => onRevoke(invitation)}
                                />
                            ),
                        )}
                    </DataTable>
                )}
            </ListRegion>
        </>
    );
}
