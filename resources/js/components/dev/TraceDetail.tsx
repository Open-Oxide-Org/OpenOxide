import { Braces, ChevronRight, CircleAlert, Copy, X } from 'lucide-react';
import { type CSSProperties, useEffect, useRef, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import {
    attributeLanguage,
    clock,
    durationTone,
    formatUs,
    prettyJson,
    type Row,
    rulerStep,
    type Span,
    spanLabel,
    splitName,
    sqlLines,
    timeRange,
    type TraceSummary,
    waterfall,
} from '../../lib/devInspector';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { type AgentServer, useAgentServers } from './AgentsTab';
import { api, failureText } from './api';
import { Code } from './Code';
import { KIND_BADGES, Verb } from './semantic';
import { ServerIcons, ServerLabel } from './ServerLabel';
import { STATUS_TEXT, traceStatus } from './traceStatus';

/** On a phone the timeline drops to a line of its own, clear of the connectors, so every bar shares one axis. */
const COLUMNS =
    'grid grid-cols-[minmax(0,1fr)_auto] gap-x-3 pr-4 sm:grid-cols-[minmax(0,5fr)_minmax(0,6fr)_4rem] md:grid-cols-[minmax(0,5fr)_minmax(0,6fr)_3.75rem_3.75rem]';
const TIMELINE = 'relative max-sm:order-last max-sm:col-span-2 max-sm:ml-(--axis)';

/** Where the icon of a row this deep is centred; connectors drop from there. */
const at = (depth: number) => `calc(var(--root) + ${depth} * var(--indent))`;

const tickLabel = (us: number) => (us === 0 ? '0' : formatUs(us).replace('.0 ', ' '));

export const copy = async (text: string, what: string) => {
    if (await copyText(text)) toast.success(`${what} copied`);
};

/** One trace as a waterfall; a span opens in place to show its attributes. */
export function TraceDetail({
    id,
    summary: held,
    onClose,
}: {
    id: string;
    /** Absent once the server's buffer has let go of the trace. */
    summary?: TraceSummary;
    onClose: () => void;
}) {
    const last = useRef(held);
    if (held) last.current = held;
    const summary = last.current;
    const [spans, setSpans] = useState<Span[]>([]);
    const [open, setOpen] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    // More spans may arrive while the trace is open.
    const size = summary?.spans;
    const servers = useAgentServers(5000);

    useEffect(() => {
        const controller = new AbortController();
        api<{ spans: Span[] }>(`/dev/inspector/traces/${id}`, { signal: controller.signal })
            .then((body) => {
                setSpans(body.spans);
                setError(null);
            })
            .catch((failure) => {
                if (!controller.signal.aborted) setError(failureText(failure));
            });
        return () => controller.abort();
    }, [id, size]);

    const rows = waterfall(spans);
    const { total } = timeRange(spans);
    const { verb, rest } = splitName(summary?.name ?? rows[0]?.span.name ?? 'Trace');
    const kinds = [...new Set(rows.map((row) => row.span.kind))];
    const deepest = Math.max(0, ...rows.map((row) => row.depth));
    const step = rulerStep(total);
    const ticks = Array.from({ length: Math.floor(total / step) + 1 }, (_, index) => index * step);

    return (
        <div className="flex h-full min-h-0 min-w-0 flex-col">
            <header className="flex shrink-0 items-start gap-3 border-b border-border/60 py-3 pr-2.5 pl-4">
                <div className="min-w-0 flex-1">
                    <h3 className="truncate text-sm/6 font-semibold text-foreground" title={summary?.name}>
                        {verb && (
                            <span className="mr-2 inline-flex align-middle">
                                <Verb verb={verb} http={summary?.kind === 'request'} />
                            </span>
                        )}
                        {rest}
                    </h3>
                    <p className="flex flex-wrap items-center gap-x-3 text-xs/5 text-muted-foreground tabular-nums">
                        {summary && (
                            <>
                                <DotLabel
                                    tone={traceStatus(summary).tone}
                                    className={STATUS_TEXT[traceStatus(summary).tone]}
                                >
                                    {traceStatus(summary).label}
                                </DotLabel>
                                <span className={durationTone(summary.durationUs)}>{formatUs(summary.durationUs)}</span>
                                <span>{clock(summary.startUs)}</span>
                            </>
                        )}
                        {rows.length > 0 && <span>{rows.length === 1 ? '1 span' : `${rows.length} spans`}</span>}
                    </p>
                </div>
                <div className="flex shrink-0 gap-0.5 text-muted-foreground">
                    <Button
                        variant="ghost"
                        size="icon"
                        className="size-8"
                        aria-label="Copy trace id"
                        title="Copy trace id"
                        onClick={() => void copy(id, 'Trace id')}
                    >
                        <Copy />
                    </Button>
                    <Button
                        variant="ghost"
                        size="icon"
                        className="size-8"
                        aria-label="Close trace"
                        title="Close"
                        onClick={onClose}
                    >
                        <X />
                    </Button>
                </div>
            </header>
            {rows.length === 0 ? (
                <p className="px-4 py-10 text-center text-[13px] text-muted-foreground">
                    {!error ? 'Loading…' : held ? error : 'This trace is no longer held in memory.'}
                </p>
            ) : (
                <div
                    className={cn(
                        'flex min-h-0 flex-1 flex-col [--root:34px] sm:[--root:42px]',
                        deepest > 6 ? '[--indent:12px] sm:[--indent:15px]' : '[--indent:14px] sm:[--indent:20px]',
                    )}
                    style={{ '--axis': at(deepest + 1), '--tick': `${(step / total) * 100}%` } as CSSProperties}
                >
                    <div
                        aria-hidden
                        className={cn(
                            COLUMNS,
                            'h-9 shrink-0 items-center border-b border-border/60 text-[11px] text-muted-foreground tabular-nums',
                        )}
                    >
                        <span className="pl-4 max-sm:hidden">Span</span>
                        <span className={cn(TIMELINE, 'h-full')}>
                            {ticks.map((tick) => {
                                const left = (tick / total) * 100;
                                return (
                                    <span
                                        key={tick}
                                        className="absolute inset-y-0 flex items-center"
                                        style={{ left: `${left}%` }}
                                    >
                                        <span className="absolute bottom-0 left-0 h-1.5 w-px bg-foreground/30" />
                                        <span
                                            className={cn(
                                                'whitespace-nowrap',
                                                left > 92 ? '-translate-x-full' : tick > 0 && '-translate-x-1/2',
                                            )}
                                        >
                                            {tickLabel(tick)}
                                        </span>
                                    </span>
                                );
                            })}
                        </span>
                        <span className="text-right max-md:hidden">Start</span>
                        <span className="text-right max-sm:hidden">Duration</span>
                    </div>
                    <ul className="min-h-0 flex-1 overflow-y-auto overscroll-contain py-1.5">
                        {rows.map((row) => (
                            <SpanRow
                                key={row.span.spanId}
                                row={row}
                                total={total}
                                servers={servers}
                                open={open === row.span.spanId}
                                onToggle={() => setOpen(open === row.span.spanId ? null : row.span.spanId)}
                            />
                        ))}
                    </ul>
                    <footer className="flex shrink-0 flex-wrap gap-x-4 gap-y-1 border-t border-border/60 px-4 py-2.5 text-[11px] text-muted-foreground tabular-nums">
                        {kinds.map((kind) => {
                            const { icon: Icon, label, color } = KIND_BADGES[kind];
                            return (
                                <span key={kind} className="inline-flex items-center gap-1.5">
                                    <Icon aria-hidden className={cn('size-3', color)} />
                                    {label}
                                    <span className="text-foreground">
                                        {rows.filter((row) => row.span.kind === kind).length}
                                    </span>
                                </span>
                            );
                        })}
                    </footer>
                </div>
            )}
        </div>
    );
}

/** The lines tying a row to its parent, its later siblings and its own children. */
function Connectors({ guides, hasChildren }: { guides: boolean[]; hasChildren: boolean }) {
    const depth = guides.length;
    const own = depth - 1;
    return (
        <span aria-hidden className="pointer-events-none absolute inset-0">
            {guides.map(
                (runsOn, level) =>
                    runsOn && (
                        <span
                            key={level}
                            className="absolute inset-y-0 w-px bg-foreground/20"
                            style={{ left: at(level) }}
                        />
                    ),
            )}
            {depth > 0 && (
                <span
                    // A tee off a line that runs on, a rounded corner where it ends.
                    className={cn(
                        'absolute w-[calc(var(--indent)-9px)] border-b border-foreground/20',
                        guides[own] ? 'top-[18px] ml-px' : 'top-0 h-[19px] rounded-bl-[6px] border-l',
                    )}
                    style={{ left: at(own) }}
                />
            )}
            {hasChildren && (
                <span className="absolute top-7 bottom-0 w-px bg-foreground/20" style={{ left: at(depth) }} />
            )}
        </span>
    );
}

/** The bar keeps its kind's colour, so slowness is a halo in the duration's own heat. */
const halo = (us: number) => {
    if (us >= 2_000_000) return 'ring-2 ring-rose-500/40';
    return us >= 500_000 ? 'ring-2 ring-amber-500/45' : undefined;
};

function SpanRow({
    row: { span, depth, guides, hasChildren, offsetUs, left, width },
    total,
    servers,
    open,
    onToggle,
}: {
    row: Row;
    total: number;
    servers: AgentServer[];
    open: boolean;
    onToggle: () => void;
}) {
    const server = servers.find((s) => String(s.id) === span.attributes['openoxide.server_id']);
    const { icon: Icon, label, color, bar } = KIND_BADGES[span.kind];
    const { verb, rest } = spanLabel(span);
    const keyword = verb ?? (span.kind === 'other' ? null : label.toUpperCase());
    const share = `${((span.durationUs / total) * 100).toFixed(1)}% of trace`;

    return (
        <li className="relative [contain-intrinsic-size:auto_2.25rem] [content-visibility:auto]">
            <button
                type="button"
                aria-expanded={open}
                onClick={onToggle}
                className={cn(
                    COLUMNS,
                    'group w-full cursor-pointer items-center text-left text-xs transition-colors outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset aria-expanded:bg-accent',
                )}
            >
                <span
                    className="relative flex h-9 min-w-0 items-center gap-2"
                    style={{ paddingLeft: `calc(${at(depth)} - 7px)` }}
                    title={keyword ? `${keyword} ${rest}` : rest}
                >
                    <ChevronRight
                        aria-hidden
                        className={cn(
                            'absolute left-2 size-3.5 text-muted-foreground/60 transition-[rotate,color] group-hover:text-foreground motion-reduce:transition-none sm:left-3',
                            open && 'rotate-90 text-foreground',
                        )}
                    />
                    <Icon aria-hidden className={cn('size-3.5 shrink-0', color)} />
                    {server && <ServerIcons server={server} />}
                    <span className="truncate font-mono">
                        {keyword && <span className={cn('mr-2 text-[11px] opacity-85', color)}>{keyword}</span>}
                        <span className={cn('font-medium', span.error ? 'text-danger' : 'text-foreground')}>
                            {rest}
                        </span>
                    </span>
                    {span.error && <CircleAlert aria-label="Failed" className="size-3.5 shrink-0 text-danger" />}
                </span>
                <span
                    className={cn(
                        TIMELINE,
                        'h-1.5 bg-[linear-gradient(to_right,var(--border)_1px,transparent_1px)] bg-size-[var(--tick)_100%] max-sm:-mt-1 max-sm:mb-2.5 sm:h-9',
                    )}
                >
                    <span
                        className={cn(
                            'absolute inset-y-0 min-w-[3px] rounded-[3px] after:absolute after:-inset-x-2 after:-inset-y-3 sm:inset-y-[13px]',
                            span.error ? 'bg-rose-500' : bar,
                            halo(span.durationUs),
                        )}
                        style={{ left: `min(${left}%, calc(100% - 3px))`, width: `${width}%` }}
                        title={`${tickLabel(offsetUs)} → ${tickLabel(offsetUs + span.durationUs)}\n+${formatUs(span.durationUs)} · ${share}`}
                    />
                </span>
                <span className="text-right text-muted-foreground tabular-nums max-md:hidden">
                    {tickLabel(offsetUs)}
                </span>
                <span
                    className={cn(
                        'text-right font-medium tabular-nums',
                        durationTone(span.durationUs) ?? 'text-foreground',
                    )}
                >
                    +{formatUs(span.durationUs)}
                </span>
            </button>
            <Connectors guides={guides} hasChildren={hasChildren} />
            {open && <SpanDetail span={span} depth={depth} offsetUs={offsetUs} share={share} servers={servers} />}
        </li>
    );
}

function SpanDetail({
    span,
    depth,
    offsetUs,
    share,
    servers,
}: {
    span: Span;
    depth: number;
    offsetUs: number;
    share: string;
    servers: AgentServer[];
}) {
    const attributes = Object.entries(span.attributes);
    const blocks = attributes.filter(([name, value]) => isBlock(name, value));
    const fields = attributes.filter(([name, value]) => !isBlock(name, value));

    return (
        <div className="pt-2 pr-4 pb-4" style={{ paddingLeft: `calc(${at(depth)} + 14px)` }}>
            <div className="relative divide-y divide-border/60 overflow-hidden rounded-lg border border-border bg-background text-xs/5">
                <div className="flex items-center gap-3 py-1 pr-1 pl-3">
                    <p className="flex min-w-0 flex-1 flex-wrap gap-x-4 text-muted-foreground tabular-nums">
                        <span>
                            Started at <span className="text-foreground">{tickLabel(offsetUs)}</span>
                        </span>
                        <span>
                            Took{' '}
                            <span className={durationTone(span.durationUs) ?? 'text-foreground'}>
                                {formatUs(span.durationUs)}
                            </span>
                        </span>
                        <span>{share}</span>
                    </p>
                    <CopyButton
                        label="Copy span as JSON"
                        icon={Braces}
                        onClick={() => void copy(JSON.stringify(span, null, 2), 'Span')}
                    />
                </div>
                {blocks.map(([name, value]) => (
                    <CodeBlock key={name} name={name} value={value} />
                ))}
                <dl className="grid gap-y-1 px-3 py-2.5 sm:grid-cols-[11rem_minmax(0,1fr)] sm:gap-x-4">
                    {[...fields, ['span_id', span.spanId]].map(([name, value]) => (
                        <Attribute key={name} name={name} value={value} servers={servers} />
                    ))}
                </dl>
            </div>
        </div>
    );
}

export function CopyButton({
    label,
    icon: Icon = Copy,
    onClick,
}: {
    label: string;
    icon?: typeof Copy;
    onClick: () => void;
}) {
    return (
        <Button
            variant="ghost"
            size="icon"
            className="size-8 shrink-0 text-muted-foreground"
            aria-label={label}
            title={label}
            onClick={onClick}
        >
            <Icon className="size-3.5" />
        </Button>
    );
}

/** Whether a value is long enough in form to be shown as code of its own. */
function isBlock(name: string, value: string): boolean {
    const language = attributeLanguage(name, value);
    return language === 'sql' || (language === 'json' && /^[{[]/.test(value));
}

export function CodeBlock({ name, value }: { name: string; value: string }) {
    const sql = attributeLanguage(name, value) === 'sql';
    const text = sql ? sqlLines(value) : prettyJson(value);
    return (
        <div className="min-w-0">
            <div className="flex items-center gap-2 pr-1 pl-3 text-muted-foreground">
                <span className="min-w-0 flex-1 truncate font-mono">{name}</span>
                <CopyButton
                    label={sql ? 'Copy SQL' : 'Copy JSON'}
                    onClick={() => void copy(text, sql ? 'Query' : 'Value')}
                />
            </div>
            <pre className="max-h-72 overflow-y-auto px-3 pb-3 [overflow-wrap:anywhere] whitespace-pre-wrap">
                <Code code={text} language={sql ? 'sql' : 'json'} />
            </pre>
        </div>
    );
}

function Attribute({ name, value, servers }: { name: string; value: string; servers: AgentServer[] }) {
    const language = attributeLanguage(name, value);
    return (
        <div className="contents">
            <dt className="truncate font-mono text-muted-foreground max-sm:-mb-1.5" title={name}>
                {name}
            </dt>
            <dd className="min-w-0 font-mono [overflow-wrap:anywhere] whitespace-pre-wrap">
                {name === 'openoxide.server_id' ? (
                    <ServerLabel servers={servers} id={value} />
                ) : language ? (
                    <Code code={value} language={language} />
                ) : (
                    value
                )}
            </dd>
        </div>
    );
}
