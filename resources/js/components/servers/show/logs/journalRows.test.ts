import { describe, expect, it } from 'vite-plus/test';
import { journalRows, toneOf } from './journalRows';

const entry = {
    cursor: 'c1',
    time_us: new Date(2026, 11, 9, 7, 5, 3).getTime() * 1000,
    priority: 6,
    identifier: 'sudo',
    unit: null,
    pid: 42,
    message: 'session opened',
};

describe('journalRows', () => {
    it('keeps one row per line of the text, also for messages of several lines', () => {
        const { text, rows } = journalRows([
            { ...entry, message: 'first\r\nsecond' },
            { ...entry, cursor: 'c2' },
        ]);
        expect(text.split('\n')).toEqual([
            '2026-12-09 07:05:03 sudo[42]: first',
            'second',
            '2026-12-09 07:05:03 sudo[42]: session opened',
        ]);
        expect(rows.map((row) => [row.entry, row.message])).toEqual([
            ['c1', 'first'],
            ['c1', 'second'],
            ['c2', 'session opened'],
        ]);
        expect(rows[0]).toMatchObject({ day: 'Dec 09', time: '07:05:03' });
    });
});

describe('toneOf', () => {
    it('follows the priority of the journal', () => {
        expect([0, 2, 3, 4, 5, 6, 7, null].map((priority) => toneOf(priority, 'text'))).toEqual([
            'critical',
            'critical',
            'error',
            'warning',
            null,
            null,
            'debug',
            null,
        ]);
    });

    it('reads a stated level when the daemon logs everything as info', () => {
        expect(toneOf(6, 'time="2026-12-29T11:30:09Z" level=error msg="timed out"')).toBe('error');
        expect(toneOf(6, '{"level":"warn","msg":"slow"}')).toBe('warning');
        expect(toneOf(6, '2026-12-29 11:29:52.5644 ERROR EC2RoleProvider Failed')).toBe('error');
    });

    it('does not guess from words inside a message', () => {
        expect(toneOf(6, 'Failed password for root, error ignored')).toBeNull();
        expect(toneOf(6, 'level=info msg="no error"')).toBeNull();
    });
});
