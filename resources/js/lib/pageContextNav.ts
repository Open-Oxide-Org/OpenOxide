import { Gauge } from 'lucide-react';
import { type ComponentType, type ReactNode, useSyncExternalStore } from 'react';

/** Sidebar groups a page can file its items under. */
export const CONTEXT_GROUPS = [
    { id: 'observability', label: 'Observability', icon: Gauge, defaultOpen: false },
] as const;

export type ContextGroupId = (typeof CONTEXT_GROUPS)[number]['id'];

export interface SidebarContext {
    /** Names where `backHref` leads; the sidebar shows it as "Back to …". */
    backLabel: string;
    backHref: string;
    items: {
        id: string;
        label: string;
        icon: ComponentType<{ className?: string; strokeWidth?: number }>;
        group?: ContextGroupId;
    }[];
    active: string;
    onSelect: (id: string) => void;
}

type Breadcrumbs = {
    label: string;
    href?: string;
    icon?: ReactNode;
    /** Pages beside the last crumb; with more than one, it becomes a switcher between them. */
    options?: { label: string; href: string; icon?: ReactNode; current: boolean }[];
}[];

type PageContextState = (SidebarContext & { breadcrumbs?: Breadcrumbs }) | { breadcrumbs: Breadcrumbs };

let current: PageContextState | null = null;
const listeners = new Set<() => void>();

export function setPageContext(next: PageContextState | null) {
    current = next;
    listeners.forEach((l) => l());
}

export function usePageContext(): PageContextState | null {
    return useSyncExternalStore(
        (cb) => {
            listeners.add(cb);
            return () => listeners.delete(cb);
        },
        () => current,
        () => null,
    );
}
