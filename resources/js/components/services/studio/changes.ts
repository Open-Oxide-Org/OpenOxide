/**
 * Staged edits per table. Held outside React, so switching tabs, tables or containers never drops
 * them; a full page load does, which the browser is asked to confirm.
 */
import { useSyncExternalStore } from 'react';
import { changeCount, type TableChanges } from './sql';

export const NO_CHANGES: TableChanges = { rows: {}, inserts: [] };

const staged = new Map<string, TableChanges>();
const listeners = new Set<() => void>();
const warn = (event: BeforeUnloadEvent) => event.preventDefault();

const subscribe = (listener: () => void) => {
    listeners.add(listener);
    return () => listeners.delete(listener);
};

export function stageChanges(table: string, update: (current: TableChanges) => TableChanges) {
    const next = update(staged.get(table) ?? NO_CHANGES);
    if (changeCount(next)) staged.set(table, next);
    else staged.delete(table);
    if (staged.size) window.addEventListener('beforeunload', warn);
    else window.removeEventListener('beforeunload', warn);
    listeners.forEach((listener) => listener());
}

export const useChanges = (table: string) =>
    useSyncExternalStore(
        subscribe,
        () => staged.get(table) ?? NO_CHANGES,
        () => NO_CHANGES,
    );
