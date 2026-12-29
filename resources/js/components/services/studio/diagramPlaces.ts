/** What both diagram renderers share: remembered places and the colours defined on their container. */
import type { DiagramPrefs } from './diagramLayout';

export function stored<T extends object>(key: string): T {
    try {
        const saved: unknown = JSON.parse(window.localStorage.getItem(key) ?? '{}');
        return (typeof saved === 'object' && saved ? saved : {}) as T;
    } catch {
        return {} as T;
    }
}

export function store(key: string, value: unknown) {
    try {
        window.localStorage.setItem(key, JSON.stringify(value));
    } catch {
        // Storage can be unavailable; the choice still holds for this visit.
    }
}

/** Where tables were dragged to, per arrangement, since each card size and layout has its own places. */
export type Positions = Record<string, Record<string, { x: number; y: number }>>;

export const arrangement = ({ layout, columns, indexes }: DiagramPrefs) => `v5:${layout}:${columns}:${indexes}`;

export const DIAGRAM_COLORS =
    '[--erd-canvas:color-mix(in_srgb,var(--foreground)_5%,var(--background))] [--erd-card:var(--card)] [--erd-pk:var(--st-warning-fg)] [--erd-header:color-mix(in_srgb,var(--foreground)_6%,var(--card))] dark:[--erd-canvas:var(--background)] dark:[--erd-card:color-mix(in_srgb,var(--foreground)_8%,var(--background))] dark:[--erd-header:color-mix(in_srgb,var(--foreground)_14%,var(--background))]';
