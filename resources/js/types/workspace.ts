export type WorkspaceRole = 'owner' | 'admin' | 'member';

export interface WorkspaceSummary {
    id: number;
    name: string;
    slug: string;
    role: WorkspaceRole;
    is_personal: boolean;
    photo_url: string | null;
    starred: boolean;
}

export interface WorkspaceMemberView {
    id: number;
    user_id: number;
    name: string;
    email: string;
    role: WorkspaceRole;
}

export interface WorkspaceInvitationView {
    id: number;
    email: string;
    role: Exclude<WorkspaceRole, 'owner'>;
    token: string;
    expires_at: string;
}

export interface MailProviderOption {
    id: number;
    name: string;
    from_address: string;
    is_default: boolean;
}

export interface WorkspaceSettingsData {
    members: WorkspaceMemberView[];
    invitations: WorkspaceInvitationView[];
    mail_providers: MailProviderOption[];
}

export interface SharedWorkspaces {
    /** The viewer is the workspace's only member. */
    solo: boolean;
    active: WorkspaceSummary;
    all: WorkspaceSummary[];
}

export const ROLE_LABEL: Record<WorkspaceRole, string> = {
    owner: 'Owner',
    admin: 'Admin',
    member: 'Member',
};

export const canManageWorkspace = (role: WorkspaceRole) => role !== 'member';
