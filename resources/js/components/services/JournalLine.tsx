import type { ReactNode } from 'react';
import { stripAnsi } from '../../lib/logFormat';
import { cn } from '../../lib/utils';

export type JournalTone = 'critical' | 'error' | 'warning' | 'debug';

/** What the journal knows about one line of the log text. */
export interface JournalRow {
    /** The entry the line belongs to; a message can hold several lines. */
    entry: string;
    /** Which of them this is, from 0. */
    part: number;
    day: string;
    time: string;
    stamp: string;
    identifier: string | null;
    pid: number | null;
    /** `sudo[42]: `, as it stands before the message in the text. */
    prefix: string;
    message: string;
    tone: JournalTone | null;
}

/** The label carries the colour; the message only leans towards it, so a run of errors stays readable. */
const TONES: Record<JournalTone, { label: string; badge: string; row: string; text: string }> = {
    critical: {
        label: 'crit',
        badge: 'text-[color-mix(in_oklab,var(--destructive)_85%,var(--foreground))]',
        row: 'bg-destructive/6 shadow-[inset_2px_0_0_var(--destructive)]',
        text: 'font-medium text-[color-mix(in_oklab,var(--destructive)_35%,var(--foreground))]',
    },
    error: {
        label: 'err',
        badge: 'text-[color-mix(in_oklab,var(--destructive)_85%,var(--foreground))]',
        row: 'bg-destructive/3 shadow-[inset_2px_0_0_color-mix(in_oklab,var(--destructive)_60%,transparent)]',
        text: 'text-[color-mix(in_oklab,var(--destructive)_30%,var(--foreground))]',
    },
    warning: {
        label: 'warn',
        badge: 'text-[color-mix(in_oklab,var(--warning)_80%,var(--foreground))]',
        row: 'shadow-[inset_2px_0_0_color-mix(in_oklab,var(--warning-solid)_50%,transparent)]',
        text: 'text-[color-mix(in_oklab,var(--warning)_15%,var(--foreground))]',
    },
    debug: { label: '', badge: '', row: '', text: 'text-muted-foreground' },
};

/** The part of a message that says where it comes from: a second timestamp, or `pam_unix(sudo:session):`. */
const LEAD =
    /^(?:\d{4}[-/]\d{2}[-/]\d{2}[T ][\d:.,]+Z?(?=\s)|(?!(?:error|fatal|warning):)[\w.@/-]+(?:\([^()]*\))?:(?=\s))/i;
/** Only whole `key=value` words, so `ubuntu(uid=0)` stays in one piece. */
const PAIR = /(?<!\S)([A-Za-z_][\w.-]*=)("(?:\\.|[^"\\])*"|[^\s"]+)/g;
const REPEATED_KEYS = new Set(['time=', 'ts=', 'level=']);

function renderText(text: string): ReactNode {
    const lead = LEAD.exec(text)?.[0] ?? '';
    const rest = text.slice(lead.length);
    const parts: ReactNode[] = [];
    let last = 0;
    for (const pair of rest.matchAll(PAIR)) {
        const [whole, key, value] = pair;
        const quiet = REPEATED_KEYS.has(key);
        parts.push(
            rest.slice(last, pair.index),
            <span key={pair.index} className="text-muted-foreground">
                {quiet ? whole : key}
            </span>,
            quiet ? '' : value,
        );
        last = pair.index + whole.length;
    }
    parts.push(rest.slice(last));
    return (
        <>
            {lead && <span className="text-muted-foreground">{lead}</span>}
            {parts}
        </>
    );
}

/** Width of the source column, for the longest name up to a point. */
export function sourceWidth(rows: JournalRow[]): string {
    const longest = rows.reduce((width, row) => Math.max(width, row.prefix.length - 2), 0);
    return `${Math.min(longest, 20) + 0.5}ch`;
}

/** One journal line: when, who, and what was said. Expects a size container and `--source` around it. */
export function JournalLine({
    row,
    previous,
    tone,
    wrap,
    searching,
    mark,
    onClick,
    children,
}: {
    row: JournalRow;
    /** The line shown above this one. */
    previous: JournalRow | undefined;
    tone: JournalTone | null;
    wrap: boolean;
    searching: boolean;
    mark: (part: string) => ReactNode;
    onClick?: () => void;
    /** Drawn instead of the message. */
    children?: ReactNode;
}) {
    const continued = previous?.entry === row.entry;
    const sameSource = previous?.identifier === row.identifier && previous?.pid === row.pid;
    const repeated = sameSource && previous?.stamp === row.stamp;
    const style = tone && TONES[tone];
    const text = stripAnsi(row.message);

    return (
        <div
            className={cn(
                'px-5 py-px hover:bg-muted @2xl:flex @2xl:gap-x-4',
                !repeated && 'pt-1.5 @2xl:pt-px',
                style?.row,
            )}
        >
            <div
                className={cn(
                    'flex min-w-0 shrink-0 gap-x-3 text-muted-foreground @2xl:gap-x-4',
                    repeated && 'hidden @2xl:flex',
                    continued && '@2xl:invisible',
                )}
            >
                <time title={row.stamp} className="shrink-0 whitespace-nowrap tabular-nums">
                    <span className="opacity-65">{mark(row.day)}</span> {mark(row.time)}
                </time>
                {row.identifier && (
                    <span
                        title={row.prefix.slice(0, -2)}
                        className={cn('flex min-w-0 @2xl:w-(--source)', sameSource && '@2xl:opacity-70')}
                    >
                        <span className="truncate text-slate-600 dark:text-slate-300">{mark(row.identifier)}</span>
                        {row.pid !== null && <span className="shrink-0">[{mark(String(row.pid))}]</span>}
                    </span>
                )}
            </div>
            <div
                className={cn(
                    'min-w-0 flex-1 text-foreground/90',
                    wrap ? 'wrap-anywhere whitespace-pre-wrap' : 'whitespace-pre',
                    style?.text,
                    onClick && 'cursor-pointer',
                )}
                onClick={onClick}
            >
                {style?.label && !continued && (
                    <span className={cn('mr-2 font-medium select-none', style.badge)}>{style.label}</span>
                )}
                {children ?? (searching ? mark(text) : renderText(text) || ' ')}
            </div>
        </div>
    );
}
