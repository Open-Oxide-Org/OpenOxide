import { describe, expect, test } from 'vite-plus/test';
import {
    findHoles,
    findRuns,
    fitLevel,
    layoutTimeline,
    mirrorScale,
    niceCeiling,
    rateActivity,
    slotAt,
    slotMeans,
    slotPeaks,
    slotStart,
    timeTicks,
} from './chartGeometry';

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const GB = 1024 ** 3;
const NOON = Date.UTC(2026, 11, 22, 12);

describe('timeline', () => {
    const lastHour = { now: NOON + 20_000, span: HOUR, period: MINUTE, open: true };

    test('one reading a minute gets a slot each, however the recording jitters', () => {
        const times = Array.from({ length: 59 }, (_, i) => NOON - (58 - i) * MINUTE + (i % 3) * 700);
        const timeline = layoutTimeline({ ...lastHour, times, recordedUntil: times[58] });

        expect(timeline.count).toBe(60);
        expect(timeline.slots).toEqual(Array.from({ length: 59 }, (_, i) => i));
    });

    test('a recorded reading covers the minute before it and live ones the minute after', () => {
        const times = [NOON, NOON + 5_000, NOON + 15_000];
        const timeline = layoutTimeline({ ...lastHour, times, recordedUntil: NOON });

        expect(timeline.slots).toEqual([58, 59, 59]);
        expect(slotStart(timeline, 58)).toBe(NOON - MINUTE);
        expect(timeline.end).toBe(NOON + MINUTE);
        expect(slotMeans(timeline, [10, 20, 40]).slice(-2)).toEqual([10, 30]);
        expect(slotPeaks(timeline, [10, 20, 40]).slice(-2)).toEqual([10, 40]);
    });

    test('longer ranges end at the last finished period', () => {
        const times = [NOON - 20 * MINUTE, NOON];
        const day = layoutTimeline({
            times,
            recordedUntil: NOON,
            now: NOON + 8 * MINUTE,
            span: 24 * HOUR,
            period: 20 * MINUTE,
            open: false,
        });

        expect(day.count).toBe(72);
        expect(day.end).toBe(NOON);
        expect(day.slots).toEqual([70, 71]);
    });

    test('a server that stopped reporting leaves the end of the chart empty', () => {
        const timeline = layoutTimeline({
            ...lastHour,
            times: [NOON - 30 * MINUTE],
            recordedUntil: NOON - 30 * MINUTE,
        });
        const values = slotMeans(timeline, [5]);

        expect(findHoles(values)).toEqual([
            [0, 28],
            [29, 60],
        ]);
    });

    test('a server sampled less often gets wider slots instead of gaps', () => {
        const times = [NOON - 10 * MINUTE, NOON - 5 * MINUTE, NOON];
        const timeline = layoutTimeline({ ...lastHour, times, recordedUntil: NOON });

        expect(timeline.step).toBe(5 * MINUTE);
        expect(timeline.slots).toEqual([8, 9, 10]);
    });

    test('readings older than the chart and missing values are left out', () => {
        const times = [NOON - 3 * HOUR, NOON - MINUTE, NOON];
        const timeline = layoutTimeline({ ...lastHour, times, recordedUntil: NOON });

        expect(slotMeans(timeline, [99, null, 7]).filter((v) => v !== null)).toEqual([7]);
    });

    test('live readings alone are enough, and so is nothing at all', () => {
        expect(layoutTimeline({ ...lastHour, times: [NOON, NOON + 5_000], recordedUntil: null }).slots).toEqual([
            58, 59,
        ]);
        expect(layoutTimeline({ ...lastHour, times: [], recordedUntil: null })).toMatchObject({ count: 60, slots: [] });
    });

    test('a position in time finds its slot and stays inside the chart', () => {
        const timeline = layoutTimeline({ ...lastHour, times: [NOON], recordedUntil: NOON });

        expect(slotAt(timeline, slotStart(timeline, 12) + 30_000)).toBe(12);
        expect(slotAt(timeline, timeline.end + HOUR)).toBe(59);
        expect(slotAt(timeline, timeline.start - HOUR)).toBe(0);
    });
});

describe('missing readings', () => {
    test('one missed reading breaks the line but is not marked as missing data', () => {
        const values = [1, 2, null, 4, null, null, 7, 8, null, null];

        expect(findHoles(values)).toEqual([[4, 6]]);
        expect(findRuns(values)).toEqual([[0, 1], [3], [6, 7]]);
    });

    test('the newest periods only count as missing after the third', () => {
        expect(findHoles([1, null, null])).toEqual([]);
        expect(findHoles([1, null, null, null])).toEqual([[1, 4]]);
    });
});

describe('scales', () => {
    test('ceilings are round and never cut off the peak', () => {
        expect(niceCeiling(51.1, 1)).toBe(60);
        expect(niceCeiling(0.42, 1)).toBeCloseTo(0.5);
        expect(niceCeiling(65, 1024)).toBe(80);
        expect(niceCeiling(1.6 * 1024 ** 2, 1024)).toBe(2 * 1024 ** 2);
        expect(niceCeiling(1010, 1024)).toBeGreaterThanOrEqual(1010);
        expect(niceCeiling(0, 1024)).toBe(1);
    });

    test('a level is fitted to its readings but never closer than 5% of capacity', () => {
        const flat = fitLevel([387 * GB, 387.4 * GB], 474 * GB);

        expect(flat.low).toBeGreaterThan(0);
        expect(flat.high - flat.low).toBeGreaterThanOrEqual(474 * GB * 0.05);
        expect(flat.ticks.map((tick) => tick / GB)).toEqual([370, 380, 390, 400]);
    });

    test('a fitted level always contains every reading', () => {
        for (const values of [
            [36, 42.5],
            [1.1, 1.3],
            [80, 86],
            [5, 60],
        ].map((pair) => pair.map((v) => v * GB))) {
            const { low, high, ticks } = fitLevel(values, 86.3 * GB);
            expect(low).toBeLessThanOrEqual(values[0]);
            expect(high).toBeGreaterThanOrEqual(values[1]);
            expect(ticks.length).toBeLessThanOrEqual(7);
        }
    });

    test('a level that is small beside its capacity, or has none, starts at zero', () => {
        expect(fitLevel([8 * 1024 ** 2], 512 * 1024 ** 2)).toMatchObject({ low: 0, high: 10 * 1024 ** 2 });
        expect(fitLevel([300 * 1024 ** 2], null).low).toBe(0);
    });

    test('both directions of a rate share one scale and fit the plot', () => {
        const { up, down, zero, perUnit } = mirrorScale(441 * 1024, 135 * 1024, 200);

        expect(up * perUnit).toBeLessThanOrEqual(zero + 1e-9);
        expect(down * perUnit).toBeLessThanOrEqual(200 - zero + 1e-9);
        expect(mirrorScale(100, 0, 200).zero).toBe(200);
        expect(mirrorScale(0, 100, 200).zero).toBe(0);
    });

    test('rates are told apart by how much they carry', () => {
        expect(rateActivity([0, 0], [null, 0])).toBe('none');
        expect(rateActivity([28, 0], [0, 0])).toBe('quiet');
        expect(rateActivity([28, 0], [0, 4096])).toBe('busy');
        expect(rateActivity([null], [null])).toBe('busy');
    });
});

test('time labels sit on round clock times inside the chart', () => {
    const ticks = timeTicks(NOON + 12 * MINUTE, NOON + 72 * MINUTE, 10 * MINUTE);

    expect(ticks).toHaveLength(6);
    for (const at of ticks) expect(new Date(at).getMinutes() % 10).toBe(0);
});
