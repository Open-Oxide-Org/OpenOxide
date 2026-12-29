import { router } from '@inertiajs/react';
import { useEffect, useState } from 'react';
import { ConfirmDialog } from './ListKit';

export interface UnreachableDelete {
    target: 'service' | 'project';
    id: number;
    at: number;
}

// Outlives page changes, so going back in history does not ask again.
let lastOffered = 0;

/** Offered only after an ordinary delete was refused because the server could not be reached. */
export function ForceDeleteDialog({ refused }: { refused: UnreachableDelete | null | undefined }) {
    const [target, setTarget] = useState<UnreachableDelete | null>(null);

    useEffect(() => {
        if (!refused || refused.at === lastOffered) return;
        lastOffered = refused.at;
        setTarget(refused);
    }, [refused?.at]);

    const project = target?.target === 'project';

    return (
        <ConfirmDialog
            open={!!target}
            onClose={() => setTarget(null)}
            onConfirm={() => {
                if (target) router.delete(`/${target.target}s/${target.id}?force=true`);
            }}
            title="Server unreachable"
            description={
                project
                    ? 'Host cleanup could not run, so the project was kept. You can retry once the server is back online.'
                    : 'Host cleanup could not run, so the service was kept. You can retry once the server is back online.'
            }
            confirmLabel="Force delete (panel only)"
        >
            <p className="mt-3 rounded-md border border-destructive/30 bg-destructive/10 p-3 text-xs leading-relaxed text-foreground">
                Force delete removes only the panel record{project ? 's' : ''}. Containers on the offline VPS will NOT
                be stopped and will become unmanaged, and their volumes and routes may stay. Remove them on the server
                when it is back online.
            </p>
        </ConfirmDialog>
    );
}
