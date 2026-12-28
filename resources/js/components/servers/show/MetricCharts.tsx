import {
    createContext,
    type CSSProperties,
    type PointerEvent,
    type ReactNode,
    useContext,
    useId,
    useLayoutEffect,
    useMemo,
    useRef,
    useState,
} from 'react';
import { cn } from '../../../lib/utils';
import { formatBytes } from '../../shared/serviceStats';
import {
    findHoles,
    findRuns,
    fitLevel,
    mirrorScale,
    niceCeiling,
    peakOf,
    present,
    rateActivity,
    type Reading,
    slotAt,
    slotStart,
    type Timeline,
    timeTicks,
} from './chartGeometry';

/** The stretch of time a chart covers; `tick` is the time between its labels. */
export interface ChartRange {
    id: string;
    words: string;
    ms: number;
    tick: number;
}

/** Each metric's color on every chart; `alt` is its second direction (TX, Write). */
export const METRIC_TONES = {
    cpu: { main: 'text-metric-cpu' },
    memory: { main: 'text-metric-memory' },
    disk: { main: 'text-metric-disk', alt: 'text-metric-disk-alt' },
    network: { main: 'text-metric-network', alt: 'text-metric-network-alt' },
} as const;

interface Tone {
    main: string;
    alt?: string;
}

export type MetricChart =
    /** Usage over each period, with its highest reading above the average when `peaks` are known. */
    | { form: 'columns'; values: Reading[]; peaks?: Reading[]; floor: number; ceiling?: number }
    /** An amount that is held, on a scale fitted to its readings. */
    | { form: 'level'; values: Reading[]; capacity: number | null }
    /** Two opposite directions of traffic on one scale. */
    | { form: 'flow'; values: Reading[]; opposite: Reading[]; labels: [string, string] };

const TOP = 14;
const AXIS = 18;
const GLIDE: KeyframeAnimationOptions = { duration: 700, easing: 'cubic-bezier(0.32, 0.72, 0, 1)' };
const GRID_LINE = 'stroke-border [shape-rendering:crispEdges]';
const ZERO_LINE = 'stroke-foreground/25 [shape-rendering:crispEdges]';
/** The shade under a fitted line: even bands that follow it, because its scale does not start at zero. */
const SHADE_BANDS = [4, 9, 15, 22, 30];

export const formatPercent = (value: number) => (value === 0 ? '0%' : `${value.toFixed(value < 1 ? 2 : 1)}%`);
export const formatSize = (bytes: number) => formatBytes(Math.round(bytes));

/** `512 MB`, `1.5 GB`: axis labels drop the decimals a round number does not need. */
export const sizeLabel = (bytes: number) => {
    const unit = bytes >= 1024 ? Math.min(4, Math.floor(Math.log(bytes) / Math.log(1024) + 1e-9)) : 0;
    return `${Number((bytes / 1024 ** unit).toFixed(2))} ${['B', 'KB', 'MB', 'GB', 'TB'][unit]}`;
};
export const rateLabel = (bytes: number) => `${sizeLabel(bytes)}/s`;
export const percentLabel = (value: number) => `${Number(value.toFixed(2))}%`;

const clockTime = (at: number) => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const day = (at: number) => new Date(at).toLocaleDateString([], { month: 'short', day: 'numeric' });
const slotTime = (at: number, range: ChartRange) =>
    range.ms < 86_400_000 ? clockTime(at) : `${day(at)}, ${clockTime(at)}`;

const activityOf = (chart: MetricChart) =>
    chart.form === 'flow' ? rateActivity(chart.values, chart.opposite) : 'busy';

/** The slot being read, as a time so that a live update keeps the same reading selected on every chart. */
const ReadingContext = createContext<{ at: number | null; read: (at: number | null) => void }>({
    at: null,
    read: () => {},
});

/** Two columns that share the height left on the page; rows with nothing much to show stay short. */
export function MetricGrid({ charts, children }: { charts: MetricChart[]; children: ReactNode }) {
    const [at, setAt] = useState<number | null>(null);
    const reading = useMemo(() => ({ at, read: setAt }), [at]);
    const rows = [charts.slice(0, 2), charts.slice(2, 4)].map((row) =>
        row.every((chart) => activityOf(chart) !== 'busy') ? 'auto' : 'minmax(min-content, 1fr)',
    );
    return (
        <ReadingContext value={reading}>
            <div
                className="grid shrink-0 grow gap-4 xl:grid-cols-2 xl:grid-rows-(--chart-rows)"
                style={{ '--chart-rows': rows.join(' ') } as CSSProperties}
            >
                {children}
            </div>
        </ReadingContext>
    );
}

/** Roughly how wide a chart label is drawn at 10px. */
const labelWidth = (text: string) =>
    Array.from(text).reduce((sum, char) => sum + (char === '%' ? 8.3 : /[ ./:,]/.test(char) ? 3 : 6), 0);

/** The room beside the plot for its longest axis label, so that labels end at the card's padding. */
const gutterFor = (ticks: Drawing['ticks']) => {
    const longest = Math.max(0, ...ticks.map((tick) => labelWidth(tick.label ?? '')));
    return longest && Math.ceil(longest) + 8;
};

function BigValue({ text, className }: { text: string; className: string }) {
    const [, amount, unit] = /^([\d.,]+)\s*(.*)$/.exec(text) ?? [null, text, ''];
    return (
        <p
            className={cn(
                'font-semibold tracking-[-0.02em] whitespace-nowrap text-foreground tabular-nums',
                className,
                // Last, because a font size after it would drop it.
                'leading-8',
            )}
        >
            {amount}
            {unit && (
                <span
                    className={cn(
                        'text-[0.58em] leading-none font-medium tracking-normal text-muted-foreground',
                        unit !== '%' && 'ml-[0.16em]',
                    )}
                >
                    {unit}
                </span>
            )}
        </p>
    );
}

function UsageBar({ share, tone, className }: { share: number; tone: Tone; className?: string }) {
    return (
        <div aria-hidden className={cn('h-1 overflow-hidden rounded-full', tone.main, className)}>
            <div className="h-full bg-current/20">
                <div
                    className={cn(
                        'h-full rounded-full bg-current transition-[width] duration-700 ease-[cubic-bezier(0.32,0.72,0,1)] motion-reduce:transition-none',
                        share > 0 && 'min-w-0.5',
                    )}
                    style={{ width: `${Math.min(100, Math.max(0, share * 100))}%` }}
                />
            </div>
        </div>
    );
}

/** A column that is rounded where the data ends and square on the zero line. */
function columnPath(x: number, zero: number, width: number, height: number, direction: 1 | -1): string {
    const r = Math.min(2.5, width / 2, height);
    const d = -direction;
    return `M${x} ${zero}v${d * (height - r)}q0 ${d * r} ${r} ${d * r}h${width - 2 * r}q${r} 0 ${r} ${-d * r}v${-d * (height - r)}z`;
}

interface PlotFrame {
    width: number;
    height: number;
    baseline: number;
    right: number;
    slotWidth: number;
    columnWidth: number;
    left: (slot: number) => number;
    middle: (slot: number) => number;
}

function plotFrame(width: number, height: number, timeline: Timeline, gutter: number): PlotFrame {
    const right = Math.max(0, width - gutter);
    const slotWidth = right / timeline.count;
    const columnWidth = Math.max(1.5, Math.min(slotWidth - Math.min(3, Math.max(1, slotWidth * 0.2)), 22));
    return {
        width,
        height,
        baseline: Math.max(TOP, height - AXIS),
        right,
        slotWidth,
        columnWidth,
        left: (slot) => slot * slotWidth + (slotWidth - columnWidth) / 2,
        middle: (slot) => (slot + 0.5) * slotWidth,
    };
}

interface Drawing {
    ticks: { y: number; label?: string; zero?: boolean }[];
    /** One element per slot, so a single column can be picked out while reading. */
    column?: (slot: number) => ReactNode;
    marks?: ReactNode;
    /** The highest reading, written above its column. */
    peak?: { slot: number; y: number; value: number };
    pointY?: (slot: number) => number | null;
}

function drawColumns(
    chart: Extract<MetricChart, { form: 'columns' }>,
    frame: PlotFrame,
    label: (value: number) => string,
    fill: string,
    open: boolean,
): Drawing {
    const { baseline, columnWidth, left } = frame;
    const tops = chart.values.map((value, slot) => (value === null ? null : Math.max(value, chart.peaks?.[slot] ?? 0)));
    const highest = peakOf(tops);
    const ceiling = Math.min(chart.ceiling ?? Infinity, niceCeiling(Math.max(highest * 1.06, chart.floor), 1));
    const y = (value: number) => baseline - (Math.min(value, ceiling) / ceiling) * (baseline - TOP);
    const slot = tops.indexOf(highest);

    return {
        ticks: [
            { y: y(ceiling), label: label(ceiling) },
            { y: y(ceiling / 2), label: label(ceiling / 2) },
            { y: baseline, label: '0', zero: true },
        ],
        column: (i) => {
            const value = chart.values[i];
            const top = tops[i];
            if (value === null || top === null) return null;
            const height = Math.max(1.5, baseline - y(value));
            const x = left(i);
            if (open && i === chart.values.length - 1) {
                return (
                    <rect
                        x={x}
                        width={columnWidth}
                        rx={Math.min(2.5, columnWidth / 2)}
                        fill="currentColor"
                        fillOpacity="0.65"
                        className="chart-live-column"
                        style={{ y: `${baseline - height}px`, height: `${height}px` }}
                    />
                );
            }
            const cap = y(top);
            const gap = baseline - height - cap;
            return (
                <>
                    {gap > 3 && (
                        <>
                            <rect
                                x={x}
                                y={cap}
                                width={columnWidth}
                                height={gap - 1.5}
                                fill="currentColor"
                                fillOpacity="0.3"
                            />
                            <rect x={x} y={cap} width={columnWidth} height="1.5" fill="currentColor" />
                        </>
                    )}
                    <path d={columnPath(x, baseline, columnWidth, height, 1)} fill={fill} />
                </>
            );
        },
        peak: highest > 0 ? { slot, y: y(highest), value: highest } : undefined,
    };
}

function drawFlow(
    chart: Extract<MetricChart, { form: 'flow' }>,
    frame: PlotFrame,
    label: (value: number) => string,
    tone: Tone,
): Drawing {
    const { baseline, columnWidth, left } = frame;
    const highest = peakOf(chart.values);
    const { up, down, zero, perUnit } = mirrorScale(highest, peakOf(chart.opposite), baseline - TOP);
    const middle = TOP + zero;
    const size = (value: Reading) => (value ? Math.max(1.5, value * perUnit - 1) : 0);
    const top = middle - up * perUnit;
    const bottom = middle + down * perUnit;

    return {
        ticks: [
            ...(up ? [{ y: top, label: label(up) }] : []),
            { y: middle, label: up && middle - top < 13 ? undefined : '0', zero: true },
            ...(down && bottom - middle > 13 ? [{ y: bottom, label: label(down) }] : []),
        ],
        column: (i) => {
            const above = size(chart.values[i]);
            const below = size(chart.opposite[i]);
            if (!above && !below) return null;
            return (
                <>
                    {above > 0 && (
                        <path d={columnPath(left(i), middle - 1, columnWidth, above, 1)} fill="currentColor" />
                    )}
                    {below > 0 && (
                        <path
                            d={columnPath(left(i), middle + 1, columnWidth, below, -1)}
                            fill="currentColor"
                            className={cn('chart-column-down', tone.alt)}
                        />
                    )}
                </>
            );
        },
        peak:
            highest > 0
                ? { slot: chart.values.indexOf(highest), y: middle - highest * perUnit, value: highest }
                : undefined,
    };
}

function drawLevel(
    chart: Extract<MetricChart, { form: 'level' }>,
    frame: PlotFrame,
    label: (value: number) => string,
    open: boolean,
): Drawing {
    const { baseline, middle, right } = frame;
    const last = chart.values.length - 1;
    const { low, high, ticks } = fitLevel(present(chart.values), chart.capacity);
    const y = (value: number) => baseline - ((value - low) / (high - low)) * (baseline - TOP);
    const x = (slot: number) => (open && slot === last ? right : middle(slot));
    const pointY = (slot: number) => {
        const value = chart.values[slot];
        return value === null || value === undefined ? null : y(value);
    };
    const end = open ? pointY(last) : null;

    return {
        ticks: ticks.map((tick) => ({ y: y(tick), label: tick ? label(tick) : '0', zero: tick === 0 })),
        pointY,
        marks: (
            <>
                {findRuns(chart.values).map((run) => {
                    const points = run.map((slot) => [x(slot).toFixed(1), y(chart.values[slot] ?? 0)] as const);
                    const [first] = points;
                    if (points.length === 1) {
                        return <circle key={run[0]} cx={first[0]} cy={first[1]} r="2.5" fill="currentColor" />;
                    }
                    const line = `M${points.map(([px, py]) => `${px} ${py.toFixed(1)}`).join('L')}`;
                    const back = (offset: number) =>
                        [...points]
                            .reverse()
                            .map(([px, py]) => `L${px} ${(py + offset).toFixed(1)}`)
                            .join('');
                    return (
                        <g key={run[0]}>
                            {low === 0 ? (
                                <path
                                    d={`${line}L${points[points.length - 1][0]} ${baseline}L${first[0]} ${baseline}Z`}
                                    fill="currentColor"
                                    fillOpacity="0.16"
                                />
                            ) : (
                                SHADE_BANDS.map((offset) => (
                                    <path
                                        key={offset}
                                        d={`${line}${back(offset)}Z`}
                                        fill="currentColor"
                                        fillOpacity="0.035"
                                    />
                                ))
                            )}
                            <path d={line} fill="none" stroke="currentColor" strokeWidth="2" strokeLinejoin="round" />
                        </g>
                    );
                })}
                {end !== null && (
                    <circle cx={right} cy={end} r="5" strokeWidth="2" className="fill-current stroke-card" />
                )}
            </>
        ),
    };
}

function Plot({
    title,
    chart,
    timeline,
    range,
    tone,
    format,
    label,
    summary,
    status,
}: {
    title: string;
    chart: MetricChart;
    timeline: Timeline;
    range: ChartRange;
    tone: Tone;
    format: (value: number) => string;
    label: (value: number) => string;
    summary: string;
    /** Shown over an empty chart. */
    status: { text: string; loading: boolean };
}) {
    const box = useRef<HTMLDivElement>(null);
    const [{ width, height }, setSize] = useState({ width: 0, height: 0 });
    const { at, read } = useContext(ReadingContext);
    const [focused, setFocused] = useState(false);
    const id = useId();
    const hasData = present(chart.values).length > 0 || (chart.form === 'flow' && present(chart.opposite).length > 0);
    const slot = at === null || !hasData ? null : slotAt(timeline, at);

    useLayoutEffect(() => {
        const element = box.current;
        if (!element) return;
        const observer = new ResizeObserver(([{ contentRect }]) =>
            setSize({ width: contentRect.width, height: Math.floor(contentRect.height) }),
        );
        observer.observe(element);
        return () => observer.disconnect();
    }, []);

    const { frame, drawing } = useMemo(() => {
        const draw = (frame: PlotFrame): Drawing | null => {
            if (!hasData) return null;
            if (chart.form === 'columns') return drawColumns(chart, frame, label, `url(#${id}-fill)`, timeline.open);
            if (chart.form === 'flow') return drawFlow(chart, frame, label, tone);
            return drawLevel(chart, frame, label, timeline.open);
        };
        // The labels depend on the height alone, so a first pass tells how much width they need.
        const gutter = gutterFor(draw(plotFrame(width, height, timeline, 0))?.ticks ?? []);
        const frame = plotFrame(width, height, timeline, gutter);
        return { frame, drawing: draw(frame) };
    }, [chart, hasData, height, id, label, timeline, tone, width]);

    // Finishing a period slides the marks one slot to the left instead of jumping.
    const moving = useRef<SVGGElement>(null);
    const drawn = useRef({ start: 0, step: 0, width: 0, hasData: false });
    useLayoutEffect(() => {
        const from = drawn.current;
        drawn.current = { start: timeline.start, step: timeline.step, width, hasData };
        const shift = ((timeline.start - from.start) / timeline.step) * frame.slotWidth;
        const sameView = from.hasData && from.step === timeline.step && from.width === width;
        if (!moving.current || !sameView || shift < 1 || shift > frame.slotWidth * 5) return;
        if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
        moving.current.animate([{ transform: `translateX(${shift}px)` }, { transform: 'none' }], GLIDE);
    }, [timeline, width, hasData, frame.slotWidth]);

    const { baseline, right, middle } = frame;
    const columns = useMemo(
        () =>
            drawing?.column &&
            Array.from({ length: timeline.count }, (_, i) => {
                const column = drawing.column?.(i);
                return (
                    column && (
                        <g
                            key={i}
                            className="chart-column"
                            style={{ animationDelay: `${Math.round((i / timeline.count) * 380)}ms` }}
                        >
                            {column}
                        </g>
                    )
                );
            }),
        [drawing, timeline.count],
    );
    const holes = useMemo(
        () =>
            hasData
                ? findHoles(
                      chart.form === 'flow' ? chart.values.map((value, i) => value ?? chart.opposite[i]) : chart.values,
                  )
                : [],
        [chart, hasData],
    );
    const clocks = timeTicks(timeline.start, timeline.end, width < 420 ? range.tick * 2 : range.tick);
    const timeOf = (index: number) => slotTime(slotStart(timeline, index), range);
    const peakText = drawing?.peak && `${format(drawing.peak.value)} at ${timeOf(drawing.peak.slot)}`;
    /** Keeps something centered on `x` inside the plot. */
    const centered = (x: number, size: number) => Math.max(size / 2, Math.min(right - size / 2, x));
    const point = slot === null ? null : (drawing?.pointY?.(slot) ?? null);
    const readSlot = (index: number) => read(slotStart(timeline, index) + timeline.step / 2);
    const readUnderPointer = (event: PointerEvent<SVGSVGElement>) => {
        if (!hasData) return;
        const x = event.clientX - event.currentTarget.getBoundingClientRect().left;
        readSlot(slotAt(timeline, timeline.start + (x / frame.slotWidth) * timeline.step));
    };
    const readout = (index: number) => {
        const say = (value: Reading | undefined) => (value == null ? 'no sample' : format(value));
        return chart.form === 'flow'
            ? `${timeOf(index)}: ${chart.labels[0]} ${say(chart.values[index])}, ${chart.labels[1]} ${say(chart.opposite[index])}`
            : `${timeOf(index)}: ${say(chart.values[index])}`;
    };

    return (
        <div
            ref={box}
            className="relative min-h-0 w-full min-w-0 flex-1 touch-pan-y overflow-hidden"
            onPointerLeave={() => read(null)}
        >
            {width > 0 && (
                <svg
                    width={width}
                    height={height}
                    role="img"
                    aria-label={`${title} over time. ${summary} Use the arrow keys to read each sample.`}
                    tabIndex={0}
                    className={cn(
                        'absolute inset-0 rounded-md text-[10px] tabular-nums outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset',
                        tone.main,
                    )}
                    onPointerDown={readUnderPointer}
                    onPointerMove={readUnderPointer}
                    onKeyDown={(event) => {
                        if (event.key === 'Escape') return read(null);
                        const step = event.key === 'ArrowLeft' ? -1 : event.key === 'ArrowRight' ? 1 : 0;
                        if (!step || !hasData) return;
                        event.preventDefault();
                        readSlot(Math.max(0, Math.min(timeline.count - 1, (slot ?? timeline.count) + step)));
                    }}
                    onFocus={() => setFocused(true)}
                    onBlur={() => {
                        setFocused(false);
                        read(null);
                    }}
                >
                    <defs>
                        <linearGradient
                            id={`${id}-fill`}
                            gradientUnits="userSpaceOnUse"
                            x1="0"
                            x2="0"
                            y1={TOP}
                            y2={baseline}
                        >
                            <stop offset="0" stopColor="currentColor" />
                            <stop offset="1" stopColor="currentColor" stopOpacity="0.72" />
                        </linearGradient>
                        <pattern
                            id={`${id}-hatch`}
                            width="7"
                            height="7"
                            patternUnits="userSpaceOnUse"
                            patternTransform="rotate(45)"
                        >
                            <rect width="2.5" height="7" className="fill-foreground/6" />
                        </pattern>
                        <clipPath id={`${id}-clip`}>
                            <rect x="0" y="0" width={right + 8} height={baseline + 1} />
                        </clipPath>
                    </defs>

                    {clocks.map((tick) => {
                        const x = ((tick - timeline.start) / timeline.step) * frame.slotWidth;
                        return (
                            <g key={tick}>
                                <line x1={x} x2={x} y1={TOP} y2={baseline} className={cn(GRID_LINE, 'opacity-60')} />
                                {x > 16 && x < right - 14 && (
                                    <text x={x} y={height - 4} textAnchor="middle" className="fill-muted-foreground">
                                        {range.tick >= 86_400_000 ? day(tick) : clockTime(tick)}
                                    </text>
                                )}
                            </g>
                        );
                    })}
                    {(drawing?.ticks ?? [{ y: TOP }, { y: baseline, zero: true }]).map((tick, i) => (
                        <g key={i}>
                            <line
                                x1="0"
                                x2={right}
                                y1={tick.y}
                                y2={tick.y}
                                className={tick.zero ? ZERO_LINE : GRID_LINE}
                            />
                            {'label' in tick && tick.label && (
                                <text x={width} y={tick.y + 3.5} textAnchor="end" className="fill-muted-foreground">
                                    {tick.label}
                                </text>
                            )}
                        </g>
                    ))}

                    {holes.map(([from, to]) => (
                        <g key={from}>
                            <rect
                                x={from * frame.slotWidth}
                                y={TOP}
                                width={(to - from) * frame.slotWidth}
                                height={baseline - TOP}
                                rx="4"
                                fill={`url(#${id}-hatch)`}
                            />
                            {(to - from) * frame.slotWidth > 84 && (
                                <text
                                    x={((from + to) / 2) * frame.slotWidth}
                                    y={(TOP + baseline) / 2 + 3}
                                    textAnchor="middle"
                                    className="chart-label fill-muted-foreground"
                                >
                                    No samples
                                </text>
                            )}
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

                    <g clipPath={`url(#${id}-clip)`}>
                        <g ref={moving} key={`${range.id}-${hasData}`}>
                            <g className={cn('chart-marks', slot !== null && columns && 'opacity-30')}>{columns}</g>
                            {drawing?.marks && <g className="chart-wipe">{drawing.marks}</g>}
                        </g>
                    </g>

                    {slot === null && drawing?.peak && peakText && (
                        <text
                            x={centered(middle(drawing.peak.slot), labelWidth(peakText))}
                            y={drawing.peak.y - 4}
                            textAnchor="middle"
                            className="chart-label chart-fade fill-foreground font-medium"
                        >
                            {peakText}
                        </text>
                    )}

                    {slot !== null && (
                        <>
                            {drawing?.column?.(slot)}
                            {point !== null && (
                                <circle
                                    cx={middle(slot)}
                                    cy={point}
                                    r="5.5"
                                    strokeWidth="2"
                                    className="fill-current stroke-card"
                                />
                            )}
                            <TimePill
                                text={timeOf(slot)}
                                x={centered(middle(slot), pillWidth(timeOf(slot)))}
                                y={height - 17}
                            />
                        </>
                    )}
                </svg>
            )}

            <span aria-live="polite" className="sr-only">
                {focused && slot !== null && readout(slot)}
            </span>

            {!hasData && (
                <div
                    role="status"
                    className="pointer-events-none absolute inset-0 flex items-center justify-center pb-1"
                >
                    <span
                        className={cn(
                            'rounded-full border border-border bg-popover px-3 py-1 text-center text-xs text-muted-foreground shadow-sm',
                            status.loading && 'animate-pulse motion-reduce:animate-none',
                        )}
                    >
                        {status.text}
                    </span>
                </div>
            )}
        </div>
    );
}

const pillWidth = (text: string) => labelWidth(text) + 12;

function TimePill({ text, x, y }: { text: string; x: number; y: number }) {
    const width = pillWidth(text);
    return (
        <g>
            <rect x={x - width / 2} y={y} width={width} height="17" rx="5" className="fill-foreground" />
            <text x={x} y={y + 12} textAnchor="middle" className="fill-background font-semibold">
                {text}
            </text>
        </g>
    );
}

export function MetricCard({
    title,
    tone,
    chart,
    timeline,
    range,
    reading,
    format,
    label,
    capacity,
    wide = false,
    note,
    loading,
    empty,
}: {
    title: string;
    tone: Tone;
    chart: MetricChart;
    timeline: Timeline;
    range: ChartRange;
    /** What is measured now; the second figure is the opposite direction of a flow. */
    reading: [number | null, (number | null)?];
    format: (value: number) => string;
    /** Writes an axis figure. */
    label: (value: number) => string;
    /** What a full usage bar stands for. */
    capacity?: number | null;
    /** Gives the usage bar the whole width, with the change over the range and what is left. */
    wide?: boolean;
    /** The line beside the value, for the slot being read or for now. */
    note?: (value: number | null, slot: number | null) => string | undefined;
    loading: boolean;
    empty: string;
}) {
    const { at } = useContext(ReadingContext);
    const activity = activityOf(chart);
    const readings = present(chart.values);
    const slot = at === null ? null : slotAt(timeline, at);
    const value = slot === null ? reading[0] : chart.values[slot];
    const shown = (figure: number | null | undefined) => (figure == null ? '—' : format(figure));
    const beside = note?.(value, slot);
    const bar = capacity ? (
        <UsageBar share={(value ?? 0) / capacity} tone={tone} className={wide ? 'h-2' : 'w-28'} />
    ) : null;

    const summary = !readings.length
        ? ''
        : chart.form === 'flow'
          ? `Highest ${chart.labels[0]} ${format(peakOf(chart.values))}, highest ${chart.labels[1]} ${format(peakOf(chart.opposite))}.`
          : `Between ${format(Math.min(...readings))} and ${format(peakOf(chart.form === 'columns' && chart.peaks ? chart.peaks : chart.values))}.`;

    return (
        <section className="flex min-w-0 flex-col gap-1 rounded-xl border border-border bg-card p-4">
            <header className="flex min-h-13 items-start justify-between gap-x-3 gap-y-1">
                <div className="min-w-0">
                    <h3 className="text-[13px] leading-5 font-medium text-foreground">{title}</h3>
                    {chart.form !== 'flow' && <BigValue text={shown(value)} className="text-[28px]" />}
                </div>
                {chart.form === 'flow' ? (
                    <div className="flex gap-4">
                        {chart.labels.map((name, i) => (
                            <div key={name}>
                                <p className="flex items-center gap-1.5 text-[11px] leading-5 text-muted-foreground">
                                    <span
                                        aria-hidden
                                        className={cn('size-2 rounded-xs bg-current', i ? tone.alt : tone.main)}
                                    />
                                    {name}
                                </p>
                                <BigValue
                                    text={shown(slot === null ? reading[i] : i ? chart.opposite[slot] : value)}
                                    className="text-xl"
                                />
                            </div>
                        ))}
                    </div>
                ) : (
                    <div className="flex flex-col items-end gap-0.5 text-right text-xs leading-5 text-muted-foreground tabular-nums">
                        {wide ? readings.length > 1 && <span>{changeOver(readings, capacity, range)}</span> : beside}
                        {!wide && bar}
                    </div>
                )}
            </header>

            {wide && bar && (
                <div className="my-1 flex flex-col gap-1.5">
                    {bar}
                    <p className="flex justify-between gap-3 text-xs text-muted-foreground tabular-nums">
                        <span>{beside}</span>
                        {value !== null && value !== undefined && capacity && (
                            <span>{format(Math.max(0, capacity - value))} free</span>
                        )}
                    </p>
                </div>
            )}

            {activity === 'none' && chart.form === 'flow' ? (
                <p className="flex min-h-21 flex-1 items-center text-xs text-muted-foreground">
                    {`No ${chart.labels[0] === 'Read' ? 'reads or writes' : 'traffic'} in the last ${range.words}`}
                </p>
            ) : (
                <div className={cn('flex min-h-0 flex-1', activity === 'quiet' ? 'min-h-21' : 'min-h-38')}>
                    <Plot
                        title={title}
                        chart={chart}
                        timeline={timeline}
                        range={range}
                        tone={tone}
                        format={format}
                        label={label}
                        summary={summary}
                        status={{ text: loading ? 'Loading samples…' : empty, loading }}
                    />
                </div>
            )}
        </section>
    );
}

/** `+500 MB in 1h`; a change too small to matter beside the capacity is none. */
function changeOver(readings: number[], capacity: number | null | undefined, range: ChartRange): string {
    const change = readings[readings.length - 1] - readings[0];
    if (Math.abs(change) < (capacity ?? 0) * 0.001) return `No change in ${range.id}`;
    return `${change > 0 ? '+' : '−'}${formatSize(Math.abs(change))} in ${range.id}`;
}
