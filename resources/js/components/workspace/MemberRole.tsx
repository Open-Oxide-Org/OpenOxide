import { Crown, Shield, User } from 'lucide-react';
import type { ReactNode } from 'react';
import { ROLE_LABEL, type WorkspaceRole } from '../../types/workspace';
import { SearchSelect } from '../ui/search-select';
import { ROLE_OPTIONS } from './settings-shared';

export const ROLE_ICON: Record<WorkspaceRole, ReactNode> = {
    owner: <Crown className="size-3.5" />,
    admin: <Shield className="size-3.5" />,
    member: <User className="size-3.5" />,
};

/** A role nobody can change from this row. */
export function MemberRole({ role }: { role: WorkspaceRole }) {
    return (
        <span className="inline-flex items-center gap-[7px]">
            <span className="shrink-0 text-muted-foreground">{ROLE_ICON[role]}</span>
            <span className="truncate">{ROLE_LABEL[role]}</span>
        </span>
    );
}

/** The same icon and label as `MemberRole`, lined up with it, as a dropdown. */
export function MemberRoleSelect({
    name,
    role,
    onChange,
}: {
    name: string;
    role: WorkspaceRole;
    onChange: (role: WorkspaceRole) => void;
}) {
    return (
        <SearchSelect
            variant="toolbar"
            aria-label={`${name} role`}
            triggerIcon={ROLE_ICON[role]}
            options={ROLE_OPTIONS}
            value={role}
            onValueChange={(next) => next !== role && onChange(next as WorkspaceRole)}
            className="-ml-2 shrink border-0 bg-transparent px-2 font-normal tracking-normal text-foreground/90 hover:bg-foreground/[0.07] focus-visible:outline-offset-0 focus-visible:outline-solid data-popup-open:bg-foreground/[0.07]"
        />
    );
}
