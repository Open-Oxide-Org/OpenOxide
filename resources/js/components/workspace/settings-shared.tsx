import { router } from '@inertiajs/react';
import type { ReactNode } from 'react';
import type { SharedWorkspaces } from '../../types/workspace';

export type WorkspaceSharedProps = {
    auth: { user: { id: number }; isPanelAdmin: boolean; workspaces: SharedWorkspaces };
};

export const ROLE_OPTIONS = [
    { value: 'member', label: 'Member', detail: 'Uses servers and projects' },
    { value: 'admin', label: 'Admin', detail: 'Also manages the workspace' },
];

export const SETTINGS_CARD = 'divide-y divide-border/60 overflow-hidden rounded-xl border border-border bg-card';

export const refreshWorkspaceSettings = () => router.reload({ only: ['workspaceSettings'] });

/** Section title with an optional hint below it and controls on the right; the card goes in `children`. */
export function SettingsSection({
    title,
    hint,
    action,
    children,
}: {
    title: string;
    hint?: string;
    action?: ReactNode;
    children: ReactNode;
}) {
    return (
        <section className="flex flex-col gap-2.5">
            <div className="flex items-center justify-between gap-3">
                <div className="min-w-0">
                    <h3 className="text-[13px] leading-5 font-medium text-foreground">{title}</h3>
                    {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
                </div>
                {action && <div className="flex shrink-0 items-center gap-2">{action}</div>}
            </div>
            {children}
        </section>
    );
}
