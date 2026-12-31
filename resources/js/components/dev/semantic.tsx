import {
    Activity,
    ArrowUpRight,
    CalendarClock,
    Database,
    Globe,
    Layers,
    type LucideIcon,
    Radio,
    Server,
    Terminal,
    Timer,
    Workflow,
    Zap,
} from 'lucide-react';
import { type SpanKind, splitName } from '../../lib/devInspector';
import { cn } from '../../lib/utils';

/** How each kind of trace or span reads: its short name, icon, text colour and waterfall bar. */
export const KIND_BADGES: Record<SpanKind, { label: string; icon: LucideIcon; color: string; bar: string }> = {
    request: { label: 'HTTP', icon: Globe, color: 'text-sky-700 dark:text-sky-400', bar: 'bg-sky-500' },
    job: { label: 'Job', icon: Layers, color: 'text-violet-700 dark:text-violet-400', bar: 'bg-violet-500' },
    command: { label: 'Cmd', icon: Terminal, color: 'text-foreground', bar: 'bg-muted-foreground/60' },
    schedule: {
        label: 'Cron',
        icon: CalendarClock,
        color: 'text-orange-700 dark:text-orange-400',
        bar: 'bg-orange-500',
    },
    tick: { label: 'Tick', icon: Timer, color: 'text-muted-foreground', bar: 'bg-muted-foreground/60' },
    workflow: { label: 'Flow', icon: Workflow, color: 'text-fuchsia-700 dark:text-fuchsia-400', bar: 'bg-fuchsia-500' },
    host_op: { label: 'Host', icon: Server, color: 'text-emerald-700 dark:text-emerald-400', bar: 'bg-emerald-500' },
    reverb: { label: 'Push', icon: Radio, color: 'text-pink-700 dark:text-pink-400', bar: 'bg-pink-500' },
    db: { label: 'SQL', icon: Database, color: 'text-amber-700 dark:text-amber-400', bar: 'bg-amber-500' },
    cache: { label: 'Cache', icon: Zap, color: 'text-teal-700 dark:text-teal-400', bar: 'bg-teal-500' },
    http: { label: 'Fetch', icon: ArrowUpRight, color: 'text-indigo-700 dark:text-indigo-400', bar: 'bg-indigo-500' },
    other: { label: 'Other', icon: Activity, color: 'text-muted-foreground', bar: 'bg-muted-foreground/60' },
};

const METHODS: Record<string, string> = {
    GET: 'bg-emerald-500/10 text-emerald-700 dark:text-emerald-400',
    POST: 'bg-sky-500/10 text-sky-700 dark:text-sky-400',
    PUT: 'bg-amber-500/10 text-amber-700 dark:text-amber-400',
    PATCH: 'bg-amber-500/10 text-amber-700 dark:text-amber-400',
    DELETE: 'bg-rose-500/10 text-rose-700 dark:text-rose-400',
};

/** A verb ahead of a name. Only HTTP methods are tinted: a SQL `DELETE` is not the same warning. */
export function Verb({ verb, http }: { verb: string; http: boolean }) {
    const tint = http ? METHODS[verb] : undefined;
    return (
        <span
            className={cn(
                'shrink-0 font-mono text-[11px] font-medium',
                tint ? cn('rounded px-1.5', tint) : 'text-muted-foreground',
            )}
        >
            {verb}
        </span>
    );
}

/** A span's name, with its verb set apart. */
export function SpanName({ name, http }: { name: string; http: boolean }) {
    const { verb, rest } = splitName(name);
    return (
        <span className="flex min-w-0 items-center gap-2 font-mono text-xs">
            {verb && <Verb verb={verb} http={http} />}
            <span className="truncate">{rest}</span>
        </span>
    );
}

/** `private-user.1`, the visibility prefix held back from the name. */
export function ChannelName({ name }: { name: string }) {
    const [, prefix, rest] = /^((?:private-encrypted-|private-|presence-)?)(.*)$/s.exec(name) ?? ['', '', name];
    return (
        <span className="truncate font-mono text-xs" title={name}>
            <span className="text-muted-foreground">{prefix}</span>
            <span className="text-foreground">{rest}</span>
        </span>
    );
}
