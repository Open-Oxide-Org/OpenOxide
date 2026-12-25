/**
 * Which tables and lines stand out. Kept outside React state so that hovering repaints only the cards whose
 * emphasis changes, and never rebuilds the nodes being dragged.
 */
import type { SchemaGraph } from '../../../lib/studioDiagram';

export type Emphasis = 'focus' | 'near' | 'dim' | null;

/** The pan to a jumped-to table, and then how long light takes to run up the line and bloom there. */
export const PAN_MS = 320;
export const PULSE_MS = 1300;
export const DRIFTING = 12;

export function createHighlightStore() {
    const listeners = new Set<() => void>();
    let schema: SchemaGraph | null = null;
    let hovered: string | null = null;
    let selected: string | null = null;
    let matched: Set<string> | null = null;
    let held = false;
    let emphasis = new Map<string, Emphasis>();
    /** Per table, the columns at either end of a line that stands out. */
    let columns = new Map<string, string>();
    let pending: ReturnType<typeof setTimeout> | undefined;
    /** The table just jumped to and the line that led there, while they pulse. */
    let arrived: string[] = [];
    let arrival: ReturnType<typeof setTimeout> | undefined;
    /** The resting lines a light is drifting along, the latest last. */
    let drifting: string[] = [];

    const notify = () => {
        for (const listener of listeners) listener();
    };

    const update = () => {
        emphasis = new Map();
        const tables = schema?.tables ?? [];
        const relations = schema?.relations ?? [];
        const lit = new Map<string, Set<string>>();
        const mark = (table: string, names: string[]) => {
            const set = lit.get(table) ?? new Set<string>();
            names.forEach((name) => set.add(name));
            lit.set(table, set);
        };
        const known = (id: string | null) =>
            !!id && (tables.some((table) => table.id === id) || relations.some((relation) => relation.id === id));
        const active = [hovered, selected].find(known);
        if (active) {
            const picked = relations.find((relation) => relation.id === active);
            const near = new Set(picked ? [picked.child, picked.parent] : [active]);
            for (const relation of relations) {
                const touches = picked ? relation === picked : relation.child === active || relation.parent === active;
                if (touches) {
                    near.add(relation.child).add(relation.parent);
                    mark(relation.child, relation.columns);
                    mark(relation.parent, relation.parentColumns);
                }
                emphasis.set(relation.id, touches ? 'near' : 'dim');
            }
            if (picked) emphasis.set(picked.id, 'focus');
            for (const { id } of tables) emphasis.set(id, id === active ? 'focus' : near.has(id) ? 'near' : 'dim');
            // A selected line stays put while the pointer looks elsewhere.
            const kept = relations.find((relation) => relation.id === selected);
            if (kept) {
                emphasis.set(kept.id, 'focus');
                mark(kept.child, kept.columns);
                mark(kept.parent, kept.parentColumns);
            }
        } else if (matched) {
            for (const { id } of tables) emphasis.set(id, matched.has(id) ? 'near' : 'dim');
        }
        columns = new Map([...lit].map(([table, names]) => [table, JSON.stringify([...names])]));
        notify();
    };

    return {
        subscribe: (listener: () => void) => {
            listeners.add(listener);
            return () => void listeners.delete(listener);
        },
        of: (id: string): Emphasis => emphasis.get(id) ?? null,
        arrivedAt: (id: string) => arrived.includes(id),
        /** Whether a line lights up from its parent's end, because that is the table being looked at. */
        fromParent: (id: string) => {
            const relation = schema?.relations.find((entry) => entry.id === id);
            const active = hovered ?? selected;
            return !!relation && relation.parent === active && relation.child !== active;
        },
        driftsAlong: (id: string) => drifting.includes(id),
        /** Sends a light along one more line, or with none stops them all. */
        drift: (id: string | null) => {
            drifting = id ? [...drifting, id].slice(-DRIFTING) : [];
            notify();
        },
        /** Pulses once, when the pan there is over. */
        arrive: (ids: string[]) => {
            clearTimeout(arrival);
            arrived = [];
            notify();
            arrival = setTimeout(() => {
                arrived = ids;
                notify();
                arrival = setTimeout(() => {
                    arrived = [];
                    notify();
                }, PULSE_MS);
            }, PAN_MS);
        },
        /** A JSON list, so a card can compare it by value. */
        columnsOf: (table: string) => columns.get(table) ?? '[]',
        graph: (next: SchemaGraph | null) => {
            schema = next;
            update();
        },
        /**
         * Ignored while the canvas is being dragged, when the pointer only passes over tables, and delayed a
         * beat so crossing the canvas does not flicker it.
         */
        hover: (id: string | null) => {
            clearTimeout(pending);
            if (held || id === hovered) return;
            pending = setTimeout(() => {
                hovered = id;
                update();
            }, 80);
        },
        hold: (next: boolean) => {
            held = next;
            clearTimeout(pending);
        },
        select: (id: string | null) => {
            if (id === selected) return;
            selected = id;
            update();
        },
        match: (next: Set<string> | null) => {
            matched = next;
            update();
        },
    };
}

export type HighlightStore = ReturnType<typeof createHighlightStore>;
