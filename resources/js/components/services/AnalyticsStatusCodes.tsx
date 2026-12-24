import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/utils';
import { niceCeiling, slotAt, slotStart, timeTicks } from '../servers/show/chartGeometry';
import { CHART_RANGES, type Report, share, STATUS_CLASSES, trafficTimeline } from './analyticsFormat';

// The Monitoring plot's frame, so both kinds of card line up.
const RIGHT = 58;
const TOP = 16;
const AXIS = 22;

type StatusKey = (typeof STATUS_CLASSES)[number]['key'];

const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });
const formatCount = (value: number) => (value < 100_000 ? value.toLocaleString() : compact.format(value));
const clockTime = (at: number) => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const day = (at: number) => new Date(at).toLocaleDateString([], { month: 'short', day: 'numeric' });

/** Responses by status class over time; each figure in the header also shows or hides its class. */
export function AnalyticsStatusCodes({ report }: { report: Report }) {
    const { series, summary, step_seconds } = report;
    const range = CHART_RANGES[report.range];
    const box = useRef<HTMLDivElement>(null);
    const [{ width, height }, setSize] = useState({ width: 0, height: 0 });
    const [slot, setSlot] = useState<number | null>(null);
    const [focused, setFocused] = useState(false);
    const [hidden, setHidden] = useState<ReadonlySet<StatusKey>>(new Set());

    useLayoutEffect(() => {
        const element = box.current;
        if (!element) return;
        const observer = new ResizeObserver(([{ contentRect }]) =>
            setSize({ width: contentRect.width, height: Math.floor(contentRect.height) }),
        );
        observer.observe(element);
        return () => observer.disconnect();
    }, []);

    const timeline = useMemo(() => trafficTimeline(series, step_seconds), [series, step_seconds]);
    const visible = STATUS_CLASSES.filter((status) => !hidden.has(status.key));
    const right = Math.max(0, width - RIGHT);
    const baseline = Math.max(TOP, height - AXIS);
    const slotWidth = right / Math.max(1, series.length);
    const columnWidth = Math.max(1.5, Math.min(slotWidth - Math.min(4, Math.max(1, slotWidth * 0.26)), 22));
    const middle = (index: number) => (index + 0.5) * slotWidth;
    const peak = Math.max(...series.map((point) => visible.reduce((sum, status) => sum + point[status.key], 0)));
    const ceiling = niceCeiling(Math.max(peak * 1.06, 4), 1);
    const y = (value: number) => baseline - (value / ceiling) * (baseline - TOP);

    const toggle = (key: StatusKey) => {
        const next = new Set(hidden);
        if (!next.delete(key)) next.add(key);
        // The last class standing stays, so the chart is never blank.
        if (next.size < STATUS_CLASSES.length) setHidden(next);
    };

    const column = (index: number) => {
        const present = visible.filter((status) => series[index][status.key] > 0);
        const x = middle(index) - columnWidth / 2;
        let below = 0;
        return present.map((status, order) => {
            const bottom = y(below);
            below += series[index][status.key];
            const top = order === present.length - 1;
            // A hairline of the card separates stacked classes.
            const tall = Math.max(1, bottom - y(below) - (top ? 0 : 1));
            const r = top ? Math.min(2.5, columnWidth / 2, tall) : 0;
            return (
                <path
                    key={status.key}
                    className={status.fill}
                    d={`M${x} ${bottom}v${r - tall}q0 ${-r} ${r} ${-r}h${columnWidth - 2 * r}q${r} 0 ${r} ${r}v${tall - r}z`}
                />
            );
        });
    };

    const timeOf = (index: number) => {
        const at = slotStart(timeline, index);
        return range.ms < 86_400_000 ? clockTime(at) : `${day(at)}, ${clockTime(at)}`;
    };
    const shown = slot === null ? summary : series[slot];
    const pill = slot === null ? null : timeOf(slot);
    const pillWidth = (pill?.length ?? 0) * 6 + 12;
    const pillX = slot === null ? 0 : Math.max(pillWidth / 2, Math.min(right - pillWidth / 2, middle(slot)));

    return (
        <section className="@container flex min-w-0 flex-col gap-3 rounded-xl border border-border bg-card p-4">
            <header className="flex min-h-14 flex-col gap-2 @sm:flex-row @sm:items-start @sm:justify-between">
                <h3 className="text-[13px] font-medium text-foreground">Status codes</h3>
                <div className="-mx-1.5 -mt-1 grid grid-cols-4 @sm:flex">
                    {STATUS_CLASSES.map((status) => {
                        const off = hidden.has(status.key);
                        return (
                            <button
                                key={status.key}
                                type="button"
                                aria-pressed={!off}
                                title={`${off ? 'Show' : 'Hide'} ${status.label} · ${status.name}`}
                                onClick={() => toggle(status.key)}
                                className={cn(
                                    'min-w-0 cursor-pointer rounded-md px-1.5 py-1 text-left tabular-nums transition-[background-color,opacity] outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring/50 @sm:w-19',
                                    off && 'opacity-45',
                                )}
                            >
                                <span className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                                    <span aria-hidden className={cn('size-2 rounded-xs', status.color)} />
                                    {status.label}
                                </span>
                                <span className="block text-xl leading-[1.15] font-semibold tracking-[-0.02em] text-foreground">
                                    {formatCount(shown[status.key])}
                                </span>
                                <span className="block text-[11px] text-muted-foreground">
                                    {share(shown[status.key], shown.requests)}
                                </span>
                            </button>
                        );
                    })}
                </div>
            </header>

            <div
                ref={box}
                className="relative min-h-52 w-full min-w-0 flex-1 touch-pan-y overflow-hidden"
                onPointerLeave={() => setSlot(null)}
            >
                {width > 0 && (
                    <svg
                        width={width}
                        height={height}
                        role="img"
                        aria-label="Status codes over time. Use the arrow keys to read each period."
                        tabIndex={0}
                        className="absolute inset-0 rounded-md text-[10px] tabular-nums outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                        onPointerMove={(event) => {
                            const x = event.clientX - event.currentTarget.getBoundingClientRect().left;
                            setSlot(slotAt(timeline, timeline.start + (x / slotWidth) * timeline.step));
                        }}
                        onKeyDown={(event) => {
                            if (event.key === 'Escape') return setSlot(null);
                            const step = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
                            if (!step) return;
                            event.preventDefault();
                            setSlot(Math.max(0, Math.min(series.length - 1, (slot ?? series.length) + step)));
                        }}
                        onFocus={() => setFocused(true)}
                        onBlur={() => {
                            setFocused(false);
                            setSlot(null);
                        }}
                    >
                        {timeTicks(timeline.start, timeline.end, width < 420 ? range.tick * 2 : range.tick).map(
                            (tick) => {
                                const x = ((tick - timeline.start) / timeline.step) * slotWidth;
                                return (
                                    <g key={tick}>
                                        <line
                                            x1={x}
                                            x2={x}
                                            y1={TOP}
                                            y2={baseline}
                                            className="stroke-border opacity-60 [shape-rendering:crispEdges]"
                                        />
                                        {x > 16 && x < right - 14 && (
                                            <text
                                                x={x}
                                                y={height - 5}
                                                textAnchor="middle"
                                                className="fill-muted-foreground"
                                            >
                                                {range.tick >= 86_400_000 ? day(tick) : clockTime(tick)}
                                            </text>
                                        )}
                                    </g>
                                );
                            },
                        )}
                        {[ceiling, ceiling / 2, 0].map((tick) => (
                            <g key={tick}>
                                <line
                                    x1="0"
                                    x2={right}
                                    y1={y(tick)}
                                    y2={y(tick)}
                                    className={cn(
                                        '[shape-rendering:crispEdges]',
                                        tick ? 'stroke-border' : 'stroke-foreground/25',
                                    )}
                                />
                                <text x={right + 8} y={y(tick) + 3.5} className="fill-muted-foreground">
                                    {compact.format(tick)}
                                </text>
                            </g>
                        ))}
                        {slot !== null && (
                            <line
                                x1={middle(slot)}
                                x2={middle(slot)}
                                y1={TOP}
                                y2={baseline}
                                className="stroke-foreground/45 [shape-rendering:crispEdges]"
                            />
                        )}
                        <g key={range.id} className={cn('chart-marks', slot !== null && 'opacity-30')}>
                            {series.map((point, index) => (
                                <g
                                    key={point.at}
                                    className="chart-column"
                                    style={{ animationDelay: `${Math.round((index / series.length) * 380)}ms` }}
                                >
                                    <g>{column(index)}</g>
                                </g>
                            ))}
                        </g>
                        {slot !== null && (
                            <>
                                {column(slot)}
                                <rect
                                    x={pillX - pillWidth / 2}
                                    y={height - 18}
                                    width={pillWidth}
                                    height="17"
                                    rx="5"
                                    className="fill-foreground"
                                />
                                <text
                                    x={pillX}
                                    y={height - 6}
                                    textAnchor="middle"
                                    className="fill-background font-semibold"
                                >
                                    {pill}
                                </text>
                            </>
                        )}
                    </svg>
                )}
                <span aria-live="polite" className="sr-only">
                    {focused &&
                        slot !== null &&
                        `${pill}: ${visible.map((status) => `${status.label} ${series[slot][status.key]}`).join(', ')}`}
                </span>
            </div>
        </section>
    );
}
