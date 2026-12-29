import { router, usePage } from '@inertiajs/react';
import { Check, ChevronsUpDown, Pencil, Plus, Search, Star, Trash2 } from 'lucide-react';
import { type ComponentProps, useState } from 'react';
import { AVATAR_RING } from '../../lib/avatarRing';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import type { SharedWorkspaces, WorkspaceSummary } from '../../types/workspace';
import { ROLE_LABEL } from '../../types/workspace';
import { ConfirmDialog } from '../ListKit';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../ui/dropdown';
import { CreateWorkspaceSheet } from './CreateWorkspaceSheet';
import { WorkspaceBadge } from './WorkspaceBadge';
import { WorkspaceSettingsSheet } from './WorkspaceSettings';

/** Why the server would refuse to delete a workspace its owner asks to delete, when that is known up front. */
function deleteRefusal(workspace: WorkspaceSummary, count: number) {
    if (workspace.is_personal) return 'A personal workspace cannot be deleted.';
    if (count === 1) return 'This is your only workspace. Create another one before deleting it.';
    return null;
}

function RowAction({ className, ...props }: ComponentProps<'button'>) {
    return (
        <button
            type="button"
            className={cn(
                'flex size-6 cursor-pointer items-center justify-center rounded-md text-muted-foreground outline-none transition-[color,background-color,opacity] hover:bg-foreground/[0.08] hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40',
                className,
            )}
            {...props}
        />
    );
}

/** Shown on hover or keyboard focus, and always where there is no hover. Its place is kept, so nothing moves. */
const REVEALED =
    'opacity-0 group-focus-within/row:opacity-100 group-hover/row:opacity-100 [@media(hover:none)]:opacity-100';

/** The sidebar's workspace picker. Switching reloads the page with the other workspace's data. */
export function WorkspaceSwitcher({ collapsed = false, onNavigate }: { collapsed?: boolean; onNavigate?: () => void }) {
    const workspaces = usePage<{ auth?: { workspaces?: SharedWorkspaces } }>().props.auth?.workspaces;
    const [open, setOpen] = useState(false);
    const [query, setQuery] = useState('');
    const [creating, setCreating] = useState(false);
    const [configuring, setConfiguring] = useState(false);
    const [deleting, setDeleting] = useState<WorkspaceSummary | null>(null);
    if (!workspaces) return null;
    const { active, all } = workspaces;
    const needle = query.trim().toLowerCase();
    const matches = needle ? all.filter((w) => w.name.toLowerCase().includes(needle)) : all;
    const changeOpen = (next: boolean) => {
        setOpen(next);
        if (!next) setQuery('');
    };

    const switchTo = (id: number, then?: () => void) => {
        changeOpen(false);
        if (id === active.id) return then?.();
        onNavigate?.();
        router.put('/active-workspace', { workspace_id: id }, { onSuccess: then });
    };

    // Only one workspace is starred at a time, so starring one shows the others without theirs at once.
    const toggleStar = (id: number, starred: boolean) =>
        router
            .optimistic<{ auth: { workspaces: SharedWorkspaces } }>(({ auth }) => {
                const restar = (w: WorkspaceSummary) => ({
                    ...w,
                    starred: w.id === id ? starred : w.starred && !starred,
                });
                return {
                    auth: {
                        ...auth,
                        workspaces: {
                            ...auth.workspaces,
                            active: restar(auth.workspaces.active),
                            all: auth.workspaces.all.map(restar),
                        },
                    },
                };
            })
            .put(`/workspaces/${id}/star`, { starred }, { preserveScroll: true, preserveState: true });

    const askToDelete = (workspace: WorkspaceSummary) => {
        const refusal = deleteRefusal(workspace, all.length);
        if (refusal) return void toast.info(refusal);
        changeOpen(false);
        setDeleting(workspace);
    };

    return (
        <>
            <DropdownMenu open={open} onOpenChange={changeOpen}>
                <DropdownMenuTrigger
                    aria-label={`Workspace: ${active.name}`}
                    title={collapsed ? active.name : undefined}
                    className={`group/trigger flex h-8 cursor-pointer items-center gap-2.5 rounded-lg p-0.5 text-left outline-none transition-colors hover:bg-sidebar-accent/50 focus-visible:ring-2 focus-visible:ring-ring/40 data-popup-open:bg-sidebar-accent ${collapsed ? 'w-8 justify-center' : 'w-full px-1.5'}`}
                >
                    <WorkspaceBadge
                        name={active.name}
                        id={active.id}
                        photoUrl={active.photo_url}
                        className={cn(
                            AVATAR_RING,
                            'size-5 object-cover text-[10px] group-hover/trigger:outline-foreground/35 group-data-popup-open/trigger:outline-foreground/35',
                        )}
                    />
                    {!collapsed && (
                        <>
                            <span className="min-w-0 flex-1 truncate text-[13px] leading-5 font-semibold tracking-[-0.01em]">
                                {active.name}
                            </span>
                            <ChevronsUpDown
                                className="size-3.5 shrink-0 text-muted-foreground/70 transition-colors group-hover/trigger:text-foreground group-data-popup-open/trigger:text-foreground"
                                strokeWidth={1.7}
                            />
                        </>
                    )}
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start" className="w-80 p-0">
                    <div className="flex items-center gap-2 border-b border-border px-3">
                        <Search className="size-3.5 shrink-0 text-muted-foreground" />
                        <input
                            type="text"
                            value={query}
                            onChange={(e) => setQuery(e.target.value)}
                            onKeyDown={(e) => {
                                if (e.key !== 'Escape') e.stopPropagation();
                            }}
                            placeholder="Search workspaces"
                            aria-label="Search workspaces"
                            autoComplete="off"
                            className="h-9 w-full bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
                        />
                    </div>
                    <div className="flex max-h-72 flex-col gap-0.5 overflow-y-auto p-1.5">
                        {matches.length === 0 && (
                            <p className="px-2.5 py-3 text-center text-[13px] text-muted-foreground">
                                No workspaces match “{query.trim()}”
                            </p>
                        )}
                        {matches.map((workspace) => {
                            const isActive = workspace.id === active.id;
                            const refusal = deleteRefusal(workspace, all.length);
                            return (
                                <div key={workspace.id} className="group/row relative">
                                    <DropdownMenuItem
                                        onClick={() => switchTo(workspace.id)}
                                        className={`gap-3 py-1.5 pr-[88px] pl-3 group-hover/row:bg-accent/70 ${isActive ? 'bg-accent/50' : ''}`}
                                    >
                                        <WorkspaceBadge
                                            name={workspace.name}
                                            id={workspace.id}
                                            photoUrl={workspace.photo_url}
                                            className={cn(AVATAR_RING, 'size-5 object-cover text-[10px]')}
                                        />
                                        <span className="min-w-0 flex-1">
                                            <span className="flex items-center gap-1.5">
                                                <span className="truncate text-[13px] font-medium">
                                                    {workspace.name}
                                                </span>
                                                {isActive && <Check aria-label="Active" className="size-3.5" />}
                                            </span>
                                            <span className="block text-[11px] leading-tight text-muted-foreground">
                                                {ROLE_LABEL[workspace.role]}
                                            </span>
                                        </span>
                                    </DropdownMenuItem>
                                    <div className="absolute inset-y-0 right-1.5 flex items-center gap-0.5">
                                        {workspace.role === 'owner' && (
                                            <RowAction
                                                aria-label={`Delete ${workspace.name}`}
                                                aria-disabled={!!refusal}
                                                title={refusal ?? 'Delete workspace'}
                                                onClick={() => askToDelete(workspace)}
                                                className={cn(
                                                    REVEALED,
                                                    refusal
                                                        ? 'cursor-not-allowed text-muted-foreground/40 hover:bg-transparent hover:text-muted-foreground/40'
                                                        : 'hover:bg-destructive/10 hover:text-destructive',
                                                )}
                                            >
                                                <Trash2 className="size-3.5" />
                                            </RowAction>
                                        )}
                                        <RowAction
                                            aria-label={`Edit ${workspace.name}`}
                                            title="Edit workspace"
                                            onClick={() => switchTo(workspace.id, () => setConfiguring(true))}
                                            className={REVEALED}
                                        >
                                            <Pencil className="size-3.5" />
                                        </RowAction>
                                        <RowAction
                                            aria-label={`${workspace.starred ? 'Unstar' : 'Star'} ${workspace.name}`}
                                            aria-pressed={workspace.starred}
                                            title={workspace.starred ? 'Unstar' : 'Pin to top'}
                                            onClick={() => toggleStar(workspace.id, !workspace.starred)}
                                            className={
                                                workspace.starred ? 'text-amber-500 hover:text-amber-500' : REVEALED
                                            }
                                        >
                                            <Star className={`size-3.5 ${workspace.starred ? 'fill-current' : ''}`} />
                                        </RowAction>
                                    </div>
                                </div>
                            );
                        })}
                    </div>
                    <DropdownMenuSeparator className="m-0" />
                    <div className="p-1.5">
                        <DropdownMenuItem
                            onClick={() => setCreating(true)}
                            className="gap-3 py-1.5 pl-3 text-[13px] text-muted-foreground"
                        >
                            <span className="flex size-5 items-center justify-center rounded-full outline outline-offset-2 outline-foreground/25 outline-dashed">
                                <Plus className="size-3.5" />
                            </span>
                            New workspace
                        </DropdownMenuItem>
                    </div>
                </DropdownMenuContent>
            </DropdownMenu>
            <CreateWorkspaceSheet open={creating} onOpenChange={setCreating} />
            <WorkspaceSettingsSheet open={configuring} onOpenChange={setConfiguring} />
            <ConfirmDialog
                open={!!deleting}
                onClose={() => setDeleting(null)}
                onConfirm={() => {
                    if (deleting)
                        router.delete(`/workspaces/${deleting.id}`, {
                            onError: (messages) => toast.error(Object.values(messages)[0]),
                        });
                }}
                title="Delete workspace"
                description={`This permanently removes "${deleting?.name}" and its memberships. Its servers and projects must be moved or deleted first. This can’t be undone.`}
                typeToConfirm={deleting?.name}
            />
        </>
    );
}
