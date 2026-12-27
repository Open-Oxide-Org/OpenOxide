/**
 * What a column's type says about a typed value. Deliberately lenient: only what no database would
 * take is refused, and the rest is left for the database to decide.
 */
export type ColumnKind =
    | 'integer'
    | 'decimal'
    | 'boolean'
    | 'uuid'
    | 'date'
    | 'time'
    | 'datetime'
    | 'json'
    | 'enum'
    | 'text'
    | 'other';

const KINDS: [ColumnKind, RegExp][] = [
    ['boolean', /^(bool|boolean|tinyint\(1\))$/],
    ['integer', /^(tinyint|smallint|mediumint|int|integer|bigint|serial|bigserial|smallserial|int2|int4|int8)\b/],
    ['decimal', /^(decimal|numeric|real|double|float|float4|float8)\b/],
    ['uuid', /^uuid$/],
    ['json', /^jsonb?$/],
    ['datetime', /^(timestamp|timestamptz|datetime)\b/],
    ['date', /^date$/],
    ['time', /^(time|timetz)\b/],
    ['enum', /^enum\(/],
    ['text', /^(text|varchar|character|char|nvarchar|nchar|citext|clob|tinytext|mediumtext|longtext|set\()/],
];

export function columnKind(type: string): ColumnKind {
    const name = type.trim().toLowerCase();
    if (name.endsWith('[]')) return 'other';
    return KINDS.find(([, pattern]) => pattern.test(name))?.[0] ?? 'other';
}

const TEXTUAL: ColumnKind[] = ['text', 'enum', 'other'];

/** An emptied value outside a text column means NULL, where the column takes it. */
export const normalize = (type: string, value: string, nullable: boolean): string | null =>
    value === '' && nullable && !TEXTUAL.includes(columnKind(type)) ? null : value;

/** Words the databases themselves read as a moment. */
const MOMENT_WORDS = /^(now|today|tomorrow|yesterday|infinity|-infinity|epoch|allballs|current_\w+)(\(\))?$/i;
const MONTH_OR_DAY = /^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec|mon|tue|wed|thu|fri|sat|sun)/i;

function moment(text: string, what: string): string | null {
    const value = text.trim();
    const iso = /^\d{4}-(\d{1,2})-(\d{1,2})/.exec(value);
    if (iso && (Number(iso[1]) < 1 || Number(iso[1]) > 12 || Number(iso[2]) < 1 || Number(iso[2]) > 31)) {
        return `invalid ${what} "${text}"`;
    }
    if (MOMENT_WORDS.test(value) || MONTH_OR_DAY.test(value) || /^[+-]?\d/.test(value)) return null;
    return `invalid ${what} "${text}"`;
}

/** Why `value` cannot go into a column of this type, or `null`. A `null` value is SQL NULL. */
export function validate(type: string, value: string | null, nullable: boolean): string | null {
    if (value === null) return nullable ? null : 'This column does not take NULL';
    const kind = columnKind(type);
    if (TEXTUAL.includes(kind)) return null;
    if (value === '') return 'A value is required';
    const text = value.trim();
    switch (kind) {
        case 'integer':
            // MySQL and SQLite keep booleans in integers.
            return /^([+-]?\d+|true|false)$/i.test(text) ? null : `invalid integer "${value}"`;
        case 'decimal':
            return /^([+-]?((\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?|infinity)|nan)$/i.test(text)
                ? null
                : `invalid number "${value}"`;
        case 'boolean':
            return /^(t|f|true|false|y|n|yes|no|on|off|\d+)$/i.test(text) ? null : `invalid boolean "${value}"`;
        case 'uuid':
            return /^\{?[0-9a-f]{8}-?([0-9a-f]{4}-?){3}[0-9a-f]{12}\}?$/i.test(text) ? null : `invalid uuid "${value}"`;
        case 'date':
            return moment(value, 'date');
        case 'time':
            return moment(value, 'time');
        case 'datetime':
            return moment(value, 'timestamp');
        case 'json':
            try {
                JSON.parse(value);
                return null;
            } catch {
                return 'invalid JSON';
            }
        default:
            return null;
    }
}

export type MomentKind = 'date' | 'time' | 'datetime';

/**
 * Puts what a native picker chose into the typed text. The text stays the source of truth, since the
 * picker knows nothing of microseconds or offsets: only the date and `HH:MM:SS` are replaced.
 */
export function spliceMoment(text: string, picked: string, kind: MomentKind): string {
    const [first, second] = picked.split('T');
    const date = kind === 'time' ? '' : first;
    let clock = kind === 'time' ? first : (second ?? '');
    if (clock.length === 5) clock += ':00';
    if (kind === 'date') {
        return /^\d{4}-\d{2}-\d{2}/.test(text) ? text.replace(/^\d{4}-\d{2}-\d{2}/, date) : date;
    }
    if (kind === 'time') {
        return /^\d{2}:\d{2}(:\d{2})?/.test(text) ? text.replace(/^\d{2}:\d{2}(:\d{2})?/, clock) : clock;
    }
    const parts = /^\d{4}-\d{2}-\d{2}(?:([ T])\d{2}:\d{2}(?::\d{2})?(.*))?$/.exec(text);
    return `${date}${parts?.[1] ?? ' '}${clock}${parts?.[2] ?? ''}`;
}

/** The text as a native picker's value, empty when it cannot read it. */
export function pickerValue(text: string, kind: MomentKind): string {
    if (kind === 'time') return /^\d{2}:\d{2}(:\d{2})?/.exec(text)?.[0] ?? '';
    const parts = /^(\d{4}-\d{2}-\d{2})(?:[ T](\d{2}:\d{2}(?::\d{2})?))?/.exec(text);
    if (!parts) return '';
    return kind === 'date' ? parts[1] : `${parts[1]}T${parts[2] ?? '00:00:00'}`;
}

/** The current moment as the column would have it typed: with an offset only where the type keeps one. */
export function nowText(kind: MomentKind, type: string, now = new Date()): string {
    if (kind === 'datetime' && /with time zone|timestamptz/i.test(type)) return now.toISOString().replace('T', ' ');
    const two = (part: number) => String(part).padStart(2, '0');
    const date = `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
    const clock = `${two(now.getHours())}:${two(now.getMinutes())}:${two(now.getSeconds())}`;
    return kind === 'date' ? date : kind === 'time' ? clock : `${date} ${clock}`;
}
