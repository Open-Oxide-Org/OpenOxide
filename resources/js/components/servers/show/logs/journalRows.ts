import type { JournalRow, JournalTone } from '../../../services/JournalLine';
import type { HostLogEntry } from './useHostLogs';

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** A level the program states itself: `level=error`, `"level":"error"` or a leading `ERROR`. */
const STATED_LEVEL =
    /(?:^|\s)level=(\w+)|"level"\s*:\s*"(\w+)"|^(?:\d[\d:.,TZ+/-]*\s+){0,2}\[?(DEBUG|WARN(?:ING)?|ERROR|FATAL|CRITICAL)\b/;

const STATED_TONES: Record<string, JournalTone> = {
    trace: 'debug',
    debug: 'debug',
    warn: 'warning',
    warning: 'warning',
    error: 'error',
    err: 'error',
    fatal: 'critical',
    critical: 'critical',
    panic: 'critical',
};

/** The journal's own priority, or what the message says when a daemon logs everything as info. */
export function toneOf(priority: number | null, message: string): JournalTone | null {
    if (priority !== null && priority <= 2) return 'critical';
    if (priority === 3) return 'error';
    if (priority === 4) return 'warning';
    if (priority === 7) return 'debug';
    const stated = STATED_LEVEL.exec(message);
    const level = stated?.[1] ?? stated?.[2] ?? stated?.[3];
    return level ? (STATED_TONES[level.toLowerCase()] ?? null) : null;
}

/** Journal entries as the text to search and copy, and one row per line of it to draw. */
export function journalRows(entries: HostLogEntry[]): { text: string; rows: JournalRow[] } {
    const pad = (value: number) => String(value).padStart(2, '0');
    const lines: string[] = [];
    const rows: JournalRow[] = [];
    for (const { cursor, time_us, priority, identifier, pid, message } of entries) {
        const at = new Date(time_us / 1000);
        const time = `${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}`;
        const stamp = `${at.getFullYear()}-${pad(at.getMonth() + 1)}-${pad(at.getDate())} ${time}`;
        const from = identifier ? `${identifier}${pid === null ? '' : `[${pid}]`}: ` : '';
        const tone = toneOf(priority, message);
        message.split(/\r?\n/).forEach((part, index) => {
            const prefix = index === 0 ? from : '';
            lines.push(index === 0 ? `${stamp} ${from}${part}` : part);
            rows.push({
                entry: cursor,
                part: index,
                day: `${MONTHS[at.getMonth()]} ${pad(at.getDate())}`,
                time,
                stamp,
                identifier,
                pid,
                prefix,
                message: part,
                tone,
            });
        });
    }
    return { text: lines.join('\n'), rows };
}
