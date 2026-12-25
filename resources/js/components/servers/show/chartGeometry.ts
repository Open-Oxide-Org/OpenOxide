export type Reading = number | null;

/** Equal stretches of time across a chart; every reading belongs to exactly one of them. */
export interface Timeline {
    start: number;
    end: number;
    step: number;
    count: number;
    /** The slot of each reading, negative when it is older than the chart. */
    slots: number[];
    /** The last slot is still being measured. */
    open: boolean;
}

const median = (values: number[]) => [...values].sort((a, b) => a - b)[Math.floor((values.length - 1) / 2)] ?? 0;
/** However rarely a server is sampled, its chart keeps at least this many slots. */
const FEWEST_SLOTS = 6;

/**
 * Lays readings out in slots. A recorded reading is stamped when the period it covers ends; anything after
 * `recordedUntil` is a live reading, which falls inside a period that has not been recorded yet.
 */
export function layoutTimeline({
    times,
    recordedUntil,
    now,
    span,
    period,
    open,
}: {
    /** Oldest first. */
    times: number[];
    recordedUntil: number | null;
    now: number;
    span: number;
    /** What one recorded reading covers. */
    period: number;
    /** Ends the chart at the period being measured now instead of the last finished one. */
    open: boolean;
}): Timeline {
    const recorded = times.filter((at) => recordedUntil !== null && at <= recordedUntil);
    const interval = median(recorded.slice(1).map((at, i) => at - recorded[i]));
    const step = Math.min(period * Math.max(1, Math.round(interval / period)), span / FEWEST_SLOTS);
    const count = Math.round(span / step);
    const anchor = recordedUntil ?? times[0] ?? now;
    // Recording jitters by a second or two around the period, live readings land anywhere inside it.
    const slotOf = (at: number) => (at <= anchor ? Math.round : Math.ceil)((at - anchor) / step);
    const last = Math.max(0, slotOf(now) - (open ? 0 : 1), ...times.map(slotOf));
    const end = anchor + last * step;
    return {
        start: end - count * step,
        end,
        step,
        count,
        slots: times.map((at) => slotOf(at) - last + count - 1),
        open,
    };
}

export const slotStart = (timeline: Timeline, slot: number) => timeline.start + slot * timeline.step;

export function slotAt(timeline: Timeline, at: number): number {
    const slot = Math.floor((at - timeline.start) / timeline.step);
    return Math.max(0, Math.min(timeline.count - 1, slot));
}

function collect(timeline: Timeline, values: (number | null | undefined)[]): number[][] {
    const slots = Array.from({ length: timeline.count }, (): number[] => []);
    values.forEach((value, i) => {
        if (value != null) slots[timeline.slots[i]]?.push(value);
    });
    return slots;
}

export const slotMeans = (timeline: Timeline, values: (number | null | undefined)[]): Reading[] =>
    collect(timeline, values).map((slot) => (slot.length ? slot.reduce((sum, v) => sum + v, 0) / slot.length : null));

export const slotPeaks = (timeline: Timeline, values: (number | null | undefined)[]): Reading[] =>
    collect(timeline, values).map((slot) => (slot.length ? Math.max(...slot) : null));

export const present = (values: Reading[]): number[] => values.filter((value) => value !== null);

export const peakOf = (values: Reading[]): number => Math.max(0, ...present(values));

/**
 * Stretches of slots `[from, to)` without a reading. A single missed reading only leaves a blank, and the end
 * gets one more slot because the newest period may not have been recorded yet.
 */
export function findHoles(values: Reading[]): [number, number][] {
    const holes: [number, number][] = [];
    let from = 0;
    values.forEach((value, slot) => {
        if (value === null) return;
        if (slot - from >= 2) holes.push([from, slot]);
        from = slot + 1;
    });
    if (values.length - from >= 3) holes.push([from, values.length]);
    return holes;
}

/** Unbroken stretches of readings as slot numbers; one missed reading already breaks the line. */
export function findRuns(values: Reading[]): number[][] {
    const runs: number[][] = [];
    values.forEach((value, slot) => {
        if (value === null) return;
        if (slot === 0 || values[slot - 1] === null) runs.push([]);
        runs[runs.length - 1].push(slot);
    });
    return runs;
}

const CEILINGS = [1, 1.5, 2, 2.5, 3, 4, 5, 6, 8, 10];

/** The nearest round number at or above `peak`, counted in `unit` (1024 for byte scales). */
export function niceCeiling(peak: number, unit: 1 | 1024): number {
    if (peak <= 0) return 1;
    const scale = unit > 1 && peak >= unit ? unit ** Math.floor(Math.log(peak) / Math.log(unit)) : 1;
    const magnitude = 10 ** Math.floor(Math.log10(peak / scale));
    const factor = CEILINGS.find((f) => f * magnitude * scale >= peak * 0.999) ?? 10;
    return factor * magnitude * scale;
}

export interface LevelScale {
    low: number;
    high: number;
    ticks: number[];
}

/** The closest a level chart zooms in, as a share of capacity, so noise is not drawn as a trend. */
const CLOSEST_ZOOM = 0.05;

/** A scale fitted around the readings, or one from zero when they are small beside the capacity. */
export function fitLevel(values: number[], capacity: number | null): LevelScale {
    const lowest = Math.min(...values);
    const highest = Math.max(...values);
    const fromZero = () => {
        const high = niceCeiling(highest * 1.05, 1024);
        return { low: 0, high, ticks: [0, high / 2, high] };
    };
    if (!capacity || lowest < capacity * CLOSEST_ZOOM) return fromZero();

    const span = Math.max((highest - lowest) * 1.35, capacity * CLOSEST_ZOOM);
    const unit = 1024 ** Math.floor(Math.log(highest) / Math.log(1024));
    const magnitude = 10 ** Math.floor(Math.log10(span / unit / 4)) * unit;
    const step = ([1, 2, 5, 10].find((f) => f * magnitude * 4 >= span) ?? 10) * magnitude;
    const middle = (highest + lowest) / 2;
    const first = Math.floor((middle - span / 2) / step);
    const last = Math.ceil((middle + span / 2) / step);
    if (first <= 0) return fromZero();
    const ticks = Array.from({ length: last - first + 1 }, (_, i) => (first + i) * step);
    return { low: ticks[0], high: ticks[ticks.length - 1], ticks };
}

/** Two directions on one scale: `zero` is the height above the shared baseline, which moves to where there is data. */
export function mirrorScale(peakUp: number, peakDown: number, height: number) {
    const up = peakUp > 0 ? niceCeiling(peakUp, 1024) : 0;
    const down = peakDown > 0 ? niceCeiling(peakDown, 1024) : 0;
    const share = !down ? 1 : !up ? 0 : Math.min(0.8, Math.max(0.2, up / (up + down)));
    const zero = height * share;
    return { up, down, zero, perUnit: Math.min(up ? zero / up : Infinity, down ? (height - zero) / down : Infinity) };
}

/** Below this many bytes a second a rate is background chatter, not work. */
const CHATTER = 1024;

export type Activity = 'none' | 'quiet' | 'busy';

export function rateActivity(...directions: Reading[][]): Activity {
    // Nothing recorded is not the same as nothing happening.
    if (directions.every((values) => present(values).length === 0)) return 'busy';
    const peak = Math.max(...directions.map(peakOf));
    if (peak === 0) return 'none';
    return peak < CHATTER ? 'quiet' : 'busy';
}

/** Round local clock times inside the chart. */
export function timeTicks(start: number, end: number, every: number): number[] {
    const offset = new Date(end).getTimezoneOffset() * 60_000;
    const ticks: number[] = [];
    for (let at = Math.ceil((start - offset) / every) * every + offset; at < end; at += every) ticks.push(at);
    return ticks;
}
