import { router, usePage } from '@inertiajs/react';
import { useEffect, useState } from 'react';
import type { WorkspaceSettingsData } from '../../types/workspace';
import { ConfirmDialog } from '../ListKit';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';
import { refreshWorkspaceSettings, type WorkspaceSharedProps } from './settings-shared';
import { WorkspaceGeneral } from './WorkspaceGeneral';

function Skeleton() {
    return (
        <div className="flex animate-pulse flex-col gap-6 px-4 py-5 sm:px-6" aria-busy="true">
            <div className="h-9 w-72 max-w-full rounded-lg bg-foreground/[0.05]" />
            <div className="h-40 rounded-xl bg-foreground/[0.05]" />
            <div className="h-52 rounded-xl bg-foreground/[0.05]" />
        </div>
    );
}

/** Photo, name, overview and the danger zone of the active workspace. */
function WorkspaceSettingsPanel({ settings }: { settings?: WorkspaceSettingsData }) {
    const { auth } = usePage<WorkspaceSharedProps>().props;
    const { active } = auth.workspaces;
    const [deleting, setDeleting] = useState(false);
    const [leaving, setLeaving] = useState(false);

    if (!settings) return <Skeleton />;

    const self = settings.members.find((member) => member.user_id === auth.user.id);

    return (
        <>
            <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto px-4 pt-3 pb-5 sm:px-6">
                <WorkspaceGeneral
                    settings={settings}
                    onDelete={() => setDeleting(true)}
                    onLeave={() => setLeaving(true)}
                />
            </div>

            <ConfirmDialog
                open={leaving}
                onClose={() => setLeaving(false)}
                onConfirm={() => {
                    if (self)
                        router.delete(`/workspace-members/${self.id}`, {
                            onFinish: () => setLeaving(false),
                        });
                }}
                title="Leave workspace"
                description={`You will lose access to "${active.name}" and everything in it.`}
                confirmLabel="Leave"
            />
            <ConfirmDialog
                open={deleting}
                onClose={() => setDeleting(false)}
                onConfirm={() =>
                    router.delete(`/workspaces/${active.id}`, {
                        onFinish: () => setDeleting(false),
                    })
                }
                title="Delete workspace"
                description={`This permanently removes "${active.name}" and its memberships. This can’t be undone.`}
                typeToConfirm={active.name}
            />
        </>
    );
}

/** Opened from the workspace switcher; members and invitations are managed on the Settings page. */
export function WorkspaceSettingsSheet({
    open,
    onOpenChange,
}: {
    open: boolean;
    onOpenChange: (open: boolean) => void;
}) {
    const props = usePage<WorkspaceSharedProps & { workspaceSettings?: WorkspaceSettingsData }>().props;
    const { active } = props.auth.workspaces;
    // A redirect after a change returns the page without the on-demand props, so keep the last ones until they reload.
    const [loaded, setLoaded] = useState<{ workspaceId: number; settings: WorkspaceSettingsData }>();
    useEffect(() => {
        if (props.workspaceSettings) setLoaded({ workspaceId: active.id, settings: props.workspaceSettings });
    }, [props.workspaceSettings, active.id]);

    useEffect(() => {
        if (open) refreshWorkspaceSettings();
    }, [open, active.id]);

    const kept = loaded?.workspaceId === active.id ? loaded.settings : undefined;

    return (
        <Sheet open={open} onOpenChange={onOpenChange}>
            <SheetContent className="p-0 data-[side=right]:max-w-[calc(100%-1.5rem)] sm:data-[side=right]:w-[480px] sm:data-[side=right]:max-w-[calc(100vw-1.5rem)]">
                <SheetHeader className="shrink-0 border-b-0 px-4 pt-5 pr-14 pb-2 sm:px-6 sm:pr-14">
                    <SheetTitle>Workspace settings</SheetTitle>
                    <SheetDescription className="truncate text-xs">
                        Photo, name and details of {active.name}.
                    </SheetDescription>
                </SheetHeader>
                <WorkspaceSettingsPanel key={active.id} settings={props.workspaceSettings ?? kept} />
            </SheetContent>
        </Sheet>
    );
}
