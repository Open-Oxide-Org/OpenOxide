import { describe, expect, it } from 'vite-plus/test';
import { addDays, addMonths, clampDay, isIsoDay, monthWeeks } from './calendarDate';

describe('calendar days', () => {
    it('rejects days that do not exist', () => {
        expect(isIsoDay('2028-02-29')).toBe(true);
        expect(isIsoDay('2027-02-29')).toBe(false);
        expect(isIsoDay('')).toBe(false);
    });

    it('steps across months, years and leap days', () => {
        expect(addDays('2026-12-31', 1)).toBe('2027-01-01');
        expect(addDays('2028-03-01', -1)).toBe('2028-02-29');
        expect(addMonths('2027-01-31', 1)).toBe('2027-02-28');
        expect(addMonths('2027-01-15', -1)).toBe('2026-12-15');
        expect(addMonths('2028-02-29', 12)).toBe('2029-02-28');
    });

    it('keeps a day inside its bounds', () => {
        expect(clampDay('2026-12-01', '2026-12-28')).toBe('2026-12-28');
        expect(clampDay('2027-02-01', undefined, '2027-01-31')).toBe('2027-01-31');
        expect(clampDay('2027-01-05', '2026-12-28', '2027-01-31')).toBe('2027-01-05');
    });

    it('always lays out six Sunday-first weeks holding the whole month', () => {
        for (const [day, first, last] of [
            ['2026-02-10', '2026-02-01', '2026-03-14'],
            ['2026-12-28', '2026-11-29', '2027-01-09'],
        ]) {
            const weeks = monthWeeks(day);
            expect(weeks.map((week) => week.length)).toEqual([7, 7, 7, 7, 7, 7]);
            expect(weeks[0][0]).toBe(first);
            expect(weeks[5][6]).toBe(last);
        }
    });
});
