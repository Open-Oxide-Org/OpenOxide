import { afterEach, beforeEach, describe, expect, it, vi } from 'vite-plus/test';
import { createHighlightStore, DRIFTING, PAN_MS, PULSE_MS } from './diagramHighlight';

describe('arrival pulse', () => {
    beforeEach(() => void vi.useFakeTimers());
    afterEach(() => void vi.useRealTimers());

    it('starts once the pan is over and settles back to rest', () => {
        const store = createHighlightStore();
        store.arrive(['table', 'line']);
        expect(store.arrivedAt('table')).toBe(false);
        vi.advanceTimersByTime(PAN_MS);
        expect([store.arrivedAt('table'), store.arrivedAt('line'), store.arrivedAt('other')]).toEqual([
            true,
            true,
            false,
        ]);
        vi.advanceTimersByTime(PULSE_MS);
        expect(store.arrivedAt('table')).toBe(false);
    });

    it('drops the earlier jump when another follows it', () => {
        const store = createHighlightStore();
        store.arrive(['first']);
        vi.advanceTimersByTime(PAN_MS / 2);
        store.arrive(['second']);
        vi.advanceTimersByTime(PAN_MS);
        expect([store.arrivedAt('first'), store.arrivedAt('second')]).toEqual([false, true]);
    });
});

describe('drifting lights', () => {
    it('lets the oldest go for a new one, and stops them all at once', () => {
        const store = createHighlightStore();
        const lines = Array.from({ length: DRIFTING + 1 }, (_, index) => `line${index}`);
        lines.forEach(store.drift);
        expect(lines.filter(store.driftsAlong)).toEqual(lines.slice(1));
        store.drift(null);
        expect(lines.some(store.driftsAlong)).toBe(false);
    });
});
