/** Calendar days as `YYYY-MM-DD` text, which sorts and compares in date order with no time zone involved. */
export type IsoDay = string;

const two = (part: number) => String(part).padStart(2, '0');

export function toIsoDay(date: Date): IsoDay {
    return `${String(date.getFullYear()).padStart(4, '0')}-${two(date.getMonth() + 1)}-${two(date.getDate())}`;
}

export function parseIsoDay(day: IsoDay): Date {
    const [year, month, date] = day.split('-').map(Number);
    const parsed = new Date(2000, month - 1, date);
    // The constructor reads years below 100 as 19xx.
    parsed.setFullYear(year, month - 1, date);
    return parsed;
}

export function isIsoDay(text: string): boolean {
    return /^\d{4}-\d{2}-\d{2}$/.test(text) && toIsoDay(parseIsoDay(text)) === text;
}

export function addDays(day: IsoDay, count: number): IsoDay {
    const date = parseIsoDay(day);
    date.setDate(date.getDate() + count);
    return toIsoDay(date);
}

/** The same day `count` months on, or that month's last day when it is shorter. */
export function addMonths(day: IsoDay, count: number): IsoDay {
    const date = parseIsoDay(day);
    const wanted = date.getDate();
    date.setDate(1);
    date.setMonth(date.getMonth() + count);
    const last = new Date(date.getFullYear(), date.getMonth() + 1, 0).getDate();
    date.setDate(Math.min(wanted, last));
    return toIsoDay(date);
}

export function clampDay(day: IsoDay, min?: IsoDay, max?: IsoDay): IsoDay {
    if (min && day < min) return min;
    if (max && day > max) return max;
    return day;
}

/** Six Sunday-first weeks around the day's month, so the grid keeps one height from month to month. */
export function monthWeeks(day: IsoDay): IsoDay[][] {
    const first = `${day.slice(0, 7)}-01`;
    const start = addDays(first, -parseIsoDay(first).getDay());
    return Array.from({ length: 6 }, (_, week) =>
        Array.from({ length: 7 }, (_, weekday) => addDays(start, week * 7 + weekday)),
    );
}
