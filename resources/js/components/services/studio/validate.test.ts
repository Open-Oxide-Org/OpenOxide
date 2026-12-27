import { describe, expect, it } from 'vite-plus/test';
import { columnKind, normalize, nowText, pickerValue, spliceMoment, validate } from './validate';

describe('column kinds', () => {
    it('reads the names of all three SQL families', () => {
        expect(['bigint', 'INTEGER', 'int(11) unsigned', 'tinyint(1)', 'numeric(10,2)'].map(columnKind)).toEqual([
            'integer',
            'integer',
            'integer',
            'boolean',
            'decimal',
        ]);
        expect(['timestamp with time zone', 'datetime(6)', 'date', 'time without time zone'].map(columnKind)).toEqual([
            'datetime',
            'datetime',
            'date',
            'time',
        ]);
        expect(['jsonb', 'uuid', "enum('a','b')", 'character varying(20)'].map(columnKind)).toEqual([
            'json',
            'uuid',
            'enum',
            'text',
        ]);
        expect(['integer[]', 'int4range', 'interval', 'mood'].map(columnKind)).toEqual([
            'other',
            'other',
            'other',
            'other',
        ]);
    });
});

describe('validation', () => {
    it('refuses what no database would take', () => {
        expect(validate('timestamp with time zone', 'zzz', false)).toBe('invalid timestamp "zzz"');
        expect(validate('date', '2024-13-40', false)).not.toBeNull();
        expect(validate('bigint', 'abc', false)).not.toBeNull();
        expect(validate('jsonb', '{a', true)).toBe('invalid JSON');
        expect(validate('uuid', '123', false)).not.toBeNull();
        expect(validate('text', null, false)).not.toBeNull();
    });

    it('leaves the unsure to the database', () => {
        for (const value of ['now', 'infinity', '2026-12-26 10:00:00.123456+05:30', 'Jan 5 2026', '1735200000']) {
            expect(validate('timestamptz', value, false)).toBeNull();
        }
        expect(validate('bigint', '9223372036854775807', false)).toBeNull();
        expect(validate('text', '', false)).toBeNull();
        expect(validate('mood', 'anything', false)).toBeNull();
    });

    it('turns an emptied non-text value into NULL only where the column takes it', () => {
        expect(normalize('integer', '', true)).toBeNull();
        expect(normalize('integer', '', false)).toBe('');
        expect(normalize('text', '', true)).toBe('');
        expect(validate('integer', '', false)).toBe('A value is required');
    });
});

describe('native pickers', () => {
    it('keeps the microseconds and offset of the typed text', () => {
        const text = '2026-01-02 03:04:05.123456+05:30';
        expect(spliceMoment(text, '2027-03-04T10:11:12', 'datetime')).toBe('2027-03-04 10:11:12.123456+05:30');
        expect(spliceMoment('2026-01-02T03:04:05Z', '2027-03-04T10:11', 'datetime')).toBe('2027-03-04T10:11:00Z');
        expect(spliceMoment('', '2027-03-04T10:11:12', 'datetime')).toBe('2027-03-04 10:11:12');
        expect(spliceMoment('03:04:05.5+01', '06:07:08', 'time')).toBe('06:07:08.5+01');
        expect(spliceMoment('2026-01-02', '2027-03-04', 'date')).toBe('2027-03-04');
    });

    it('reads typed text back and names the current moment', () => {
        expect(pickerValue('2026-01-02 03:04:05.9', 'datetime')).toBe('2026-01-02T03:04:05');
        expect(pickerValue('now', 'date')).toBe('');
        const at = new Date(2026, 0, 2, 3, 4, 5);
        expect(nowText('datetime', 'datetime', at)).toBe('2026-01-02 03:04:05');
        expect(nowText('datetime', 'timestamp with time zone', at)).toMatch(/Z$/);
    });
});
