import { usePage } from '@inertiajs/react';

/** Changes with the active workspace; key a page's body on it so no state outlives a workspace switch. */
export function useActiveWorkspaceKey(): string {
    const id = usePage<{ auth?: { workspaces?: { active: { id: number } } } }>().props.auth?.workspaces?.active.id;

    return `workspace-${id ?? 'none'}`;
}
