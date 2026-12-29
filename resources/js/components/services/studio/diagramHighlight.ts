/**
 * Which tables and lines stand out. Kept outside React state so that hovering repaints only the cards whose
 * emphasis changes, and never rebuilds the nodes being dragged.
 */
import type { SchemaGraph } from '../../../lib/studioDiagram';

export type Emphasis = 'focus' | 'near' | null;

/**
 * What fades while something stands out: nothing, the other cards, or the other cards and lines. The stylesheet
 * fades them, so only what stands out is ever rendered again.
 */
export type Focusing = 'tables' | 'all' | null;

/** The pan to a jumped-to table, and then how long light takes to run up the line and bloom there. */
export const PAN_MS = 320;
export const PULSE_MS = 1300;
export const DRIFTING = 12;

export function createHighlightStore() {
    const listeners = new Set<() => void>();
    let hovered: string | null = null;
    let selected: string | null = null;
    let matched: Set<string> | null = null;
    let held = false;
    let emphasis = new Map<string, Emphasis>();
    let focusing: Focusing = null;
    let tables = new Set<string>();
    let relations = new Map<string, SchemaGraph['relations'][number]>();
    /** Per table, the relations at either end of which it sits. */
    let touching = new Map<string, SchemaGraph['relations']>();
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
        focusing = null;
        const lit = new Map<string, Set<string>>();
        const mark = (table: string, names: string[]) => {
            const set = lit.get(table) ?? new Set<string>();
            names.forEach((name) => set.add(name));
            lit.set(table, set);
        };
        const stand = (relation: SchemaGraph['relations'][number], as: Emphasis) => {
            emphasis.set(relation.id, as);
            mark(relation.child, relation.columns);
            mark(relation.parent, relation.parentColumns);
        };
        const active = [hovered, selected].find((id) => !!id && (tables.has(id) || relations.has(id)));
        if (active) {
            focusing = 'all';
            const picked = relations.get(active);
            for (const relation of picked ? [picked] : (touching.get(active) ?? [])) {
                stand(relation, 'near');
                emphasis.set(relation.child, 'near').set(relation.parent, 'near');
            }
            emphasis.set(active, 'focus');
            // A selected line stays put while the pointer looks elsewhere.
            const kept = selected ? relations.get(selected) : undefined;
            if (kept) stand(kept, 'focus');
        } else if (matched) {
            focusing = 'tables';
            for (const id of matched) emphasis.set(id, 'near');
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
        focusing: () => focusing,
        arrivedAt: (id: string) => arrived.includes(id),
        /** Whether a line lights up from its parent's end, because that is the table being looked at. */
        fromParent: (id: string) => {
            const relation = relations.get(id);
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
            tables = new Set(next?.tables.map((table) => table.id));
            relations = new Map(next?.relations.map((relation) => [relation.id, relation]));
            touching = new Map();
            for (const relation of relations.values()) {
                for (const id of new Set([relation.child, relation.parent])) {
                    const found = touching.get(id);
                    if (found) found.push(relation);
                    else touching.set(id, [relation]);
                }
            }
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
