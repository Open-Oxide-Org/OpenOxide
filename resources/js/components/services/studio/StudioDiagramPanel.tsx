import {
    Background,
    Controls,
    type Edge,
    type EdgeProps,
    Handle,
    MiniMap,
    type Node,
    type NodeProps,
    Panel,
    Position,
    ReactFlow,
    type ReactFlowInstance,
    useInternalNode,
    useNodesState,
    getViewportForBounds,
    type Viewport,
    ViewportPortal,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import {
    ArrowDownUp,
    ArrowLeftRight,
    ArrowRight,
    Boxes,
    Check,
    CircleDashed,
    Columns3,
    Download,
    Fingerprint,
    FileCode2,
    Image as ImageIcon,
    KeyRound,
    LayoutGrid,
    Link2,
    ListTree,
    Loader2,
    RefreshCw,
    Search,
    SlidersHorizontal,
    Table2,
    TriangleAlert,
    Wand2,
    Workflow,
    X,
} from 'lucide-react';
import {
    createContext,
    type CSSProperties,
    Fragment,
    memo,
    type RefObject,
    useCallback,
    useContext,
    useEffect,
    useLayoutEffect,
    useMemo,
    useRef,
    useState,
    useSyncExternalStore,
} from 'react';
import type { StudioEngine, StudioItem } from '../../../lib/studioCompletion';
import {
    type DiagramColumn,
    type DiagramRelation,
    type DiagramTable,
    scopedGraph,
    type SchemaGraph,
} from '../../../lib/studioDiagram';
import type { StudioRead } from '../../../lib/studioStructure';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { TableEmpty } from '../../ui/table';
import { Button } from '../../ui/button';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../ui/dropdown';
import { Popover, PopoverContent, PopoverTrigger } from '../../ui/popover';
import { Switch } from '../../ui/switch';
import { exportDiagram } from './diagramExport';
import { createHighlightStore, DRIFTING, type HighlightStore, PAN_MS } from './diagramHighlight';
import {
    adjacency,
    BODY_PADDING,
    DIVIDER_GAP,
    dividerRow,
    draftRoute,
    draftRows,
    RING,
    type DiagramPrefs,
    HEADER_HEIGHT,
    indexLabel,
    type KeyRole,
    keyRoles,
    type Layout,
    LAYOUTS,
    type Rect,
    relatedIds,
    type Route,
    relationTitle,
    ROW_HEIGHT,
    shortType,
    shownColumns,
    shownIndexes,
    tableNote,
    tableSummary,
} from './diagramLayout';
import { createJob } from './diagramJobs';
import { createLightLayer, type Light, type LightLayer, type Lit } from './diagramLights';
import { lengthOf } from './diagramRouting';
import { typeFamily, typeParts } from './diagramTypeColor';
import { arrangement, DIAGRAM_COLORS, type Positions, store, stored } from './diagramPlaces';
import { RelationDetails } from './RelationDetails';
import { schemaProgressLabel, useSchemaGraph } from './useSchemaGraph';
import { ViewToolbar } from './WorkspaceHeader';
import { type DiagramHandle, WebGLDiagram } from './webgl/WebGLDiagram';

type TableView = 'data' | 'structure';

type TableNodeData = {
    table: DiagramTable;
    prefs: DiagramPrefs;
    foreignKeys: string[];
};
type TableNode = Node<TableNodeData, 'table'>;
/** `route` holds only while both cards are where it was drawn from; until there is one the line is a plain elbow. */
type RelationEdge = Edge<
    {
        relation: DiagramRelation;
        route: Route | undefined;
        /** How far down its card each end leaves, for the elbow. */
        rows: Route['rows'];
        from: string;
        to: string;
        title: string;
        /** How much of it, from the parent's end, another line of its bundle lies over. */
        trunk: number;
        /** When this line draws itself in, in milliseconds after the first one. */
        delay: number;
    },
    'relation'
>;

const OpenTable = createContext<(table: DiagramTable, view: TableView) => void>(() => {});
const Highlight = createContext<HighlightStore>(createHighlightStore());
/** Brings a referenced table into view, along the line that was followed there if one was. */
const GoToTable = createContext<(id: string, relation?: string) => void>(() => {});

/** While a new arrangement's lines draw themselves in. */
const Entering = createContext(false);

const Lighting = createContext<LightLayer | null>(null);

/** Re-renders a card or line only when its own emphasis changes, never because another one moved. */
function useEmphasis(id: string) {
    const store = useContext(Highlight);
    return useSyncExternalStore(store.subscribe, () => store.of(id));
}

function useArrival(id: string) {
    const store = useContext(Highlight);
    return useSyncExternalStore(store.subscribe, () => store.arrivedAt(id));
}

const KEY_ICONS: Record<KeyRole, { Icon: typeof KeyRound; label: string; color: string }> = {
    primary: { Icon: KeyRound, label: 'Primary key', color: 'text-(--erd-pk)' },
    foreign: { Icon: Link2, label: 'Foreign key', color: 'text-info' },
    unique: { Icon: Fingerprint, label: 'Unique', color: 'text-muted-foreground' },
};

function KeyIcon({ role, className }: { role: KeyRole; className: string }) {
    const { Icon, label, color } = KEY_ICONS[role];
    return <Icon aria-label={label} className={cn('shrink-0', color, className)} />;
}

const ColumnRow = memo(function ColumnRow({
    column,
    prefs,
    lit,
    table,
    relation,
    targetId,
    targetName,
}: {
    column: DiagramColumn;
    prefs: DiagramPrefs;
    lit: boolean;
    table: string;
    /** The line this column starts, when it is a foreign key. */
    relation: string | undefined;
    /** The table that line leads to, passed as values so an unchanged row is not rendered again. */
    targetId: string | undefined;
    targetName: string | undefined;
}) {
    const highlight = useContext(Highlight);
    const goTo = useContext(GoToTable);
    const roles = keyRoles(column);
    const title = [
        `${column.name} ${column.type}`,
        ...roles.map((role) => KEY_ICONS[role].label),
        column.nullable ? 'Nullable' : 'Not null',
        column.default === null ? null : `Default ${column.default}`,
    ]
        .filter(Boolean)
        .join('\n');
    return (
        <div
            data-column={column.name}
            data-lit={lit || undefined}
            className={cn(
                'group/row relative grid content-center items-baseline transition-colors duration-180 motion-reduce:transition-none pr-1.5 pl-2.5 font-mono text-[12px] hover:bg-muted data-lit:bg-info/15 data-lit:before:absolute data-lit:before:inset-y-0 data-lit:before:left-0 data-lit:before:w-0.5 data-lit:before:bg-info',
                prefs.keys ? 'grid-cols-[20px_minmax(0,1fr)_auto_9px]' : 'grid-cols-[minmax(0,1fr)_auto_9px]',
            )}
            style={{ height: ROW_HEIGHT }}
            title={title}
            onMouseEnter={relation ? () => highlight.hover(relation) : undefined}
            // Back to the table's own emphasis, which entering the card does not fire again.
            onMouseLeave={relation ? () => highlight.hover(table) : undefined}
        >
            {prefs.keys && (
                <span className="self-center">{roles[0] && <KeyIcon role={roles[0]} className="size-[13px]" />}</span>
            )}
            <span className="flex min-w-0 items-baseline gap-1">
                <span
                    className={cn(
                        'truncate',
                        column.primary || column.foreign ? 'text-foreground' : 'text-foreground/80',
                        column.primary && 'font-semibold',
                    )}
                >
                    {column.name}
                </span>
                {prefs.keys && roles[1] && <KeyIcon role={roles[1]} className="size-2.5 self-center" />}
                {targetId !== undefined && (
                    <span className="relative ml-auto size-3 shrink-0 self-center">
                        <span
                            aria-hidden
                            className="absolute top-1 left-1 size-1 rounded-full bg-info/70 group-hover/row:opacity-0 group-focus-within/row:opacity-0 [@media(hover:none)]:opacity-0"
                        />
                        <button
                            type="button"
                            className="nodrag absolute -inset-0.5 flex cursor-pointer items-center justify-center rounded text-info opacity-0 transition-opacity outline-none group-hover/row:opacity-100 hover:bg-info/15 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50 [@media(hover:none)]:opacity-100"
                            aria-label={`Go to ${targetName}`}
                            title={`Go to ${targetName}`}
                            onClick={(event) => {
                                event.stopPropagation();
                                goTo(targetId, relation);
                            }}
                            onDoubleClick={(event) => event.stopPropagation()}
                        >
                            <ArrowRight className="size-3" />
                        </button>
                    </span>
                )}
            </span>
            <span className={cn('max-w-[8rem] truncate text-right text-[11px]', prefs.types && 'ml-2')}>
                {prefs.types &&
                    typeParts(shortType(column.type), typeFamily(column.type)).map((part, index) => (
                        <span key={index} className={part.className}>
                            {part.text}
                        </span>
                    ))}
            </span>
            <span className="text-right text-[11px] text-(--erd-type-punctuation)">
                {prefs.nullability && column.nullable && '?'}
            </span>
        </div>
    );
});

const summaryTitle = (table: DiagramTable) =>
    [`${table.columns.length} columns`, table.rows ? `about ${table.rows.toLocaleString('en')} rows` : null]
        .filter(Boolean)
        .join(', ');

const jump =
    'nodrag flex size-5 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50';

/** Splits a name where it may wrap: after underscores and dashes, and before a capital. */
const words = (name: string) => name.split(/(?<=[_-])|(?<=[a-z0-9])(?=[A-Z])/);

/** The largest size, in diagram units, at which a name fills its card over at most two lines. */
function nameRoom(name: string, { width, height }: { width: number; height: number }, badge: boolean) {
    const parts = words(name);
    let longest = name.length;
    // The best place to break in two.
    for (let at = 1; at < parts.length; at++) {
        longest = Math.min(longest, Math.max(parts.slice(0, at).join('').length, parts.slice(at).join('').length));
    }
    const fit = (characters: number, lines: number) =>
        Math.min((width - 16) / (characters * 0.6), (height - 8) / (lines * 1.15 + (badge ? 0.8 : 0)));
    return Math.floor(Math.max(fit(name.length, 1), longest < name.length ? fit(longest, 2) : 0));
}

const CardContent = memo(function CardContent({ id, table, prefs, foreignKeys }: TableNodeData & { id: string }) {
    const open = useContext(OpenTable);
    const highlight = useContext(Highlight);
    const lit: string[] = JSON.parse(useSyncExternalStore(highlight.subscribe, () => highlight.columnsOf(id)));
    const note = tableNote(table);
    const columns = shownColumns(table, prefs.columns);
    const indexes = shownIndexes(table, prefs);
    const keyOf = useMemo(
        () =>
            new Map(
                foreignKeys.map((key) => {
                    const [column, relation, parent, name] = JSON.parse(key) as [string, string, string, string];
                    return [column, { relation, id: parent, name }];
                }),
            ),
        [foreignKeys],
    );
    const divider = dividerRow(columns);
    const jumps = (
        [
            ['data', 'Open data', Table2],
            ['structure', 'Open structure', ListTree],
        ] as const
    ).map(([view, label, Icon]) => (
        <button
            key={view}
            type="button"
            className={jump}
            aria-label={`Open ${table.name} ${view}`}
            title={label}
            onClick={(event) => {
                event.stopPropagation();
                open(table, view);
            }}
        >
            <Icon className="size-3" />
        </button>
    ));
    return (
        <>
            <div
                className="relative flex items-center gap-2 border-b border-foreground/12 bg-(--erd-header) px-2.5 group-data-[lod=far]/erd:invisible"
                style={{ height: HEADER_HEIGHT }}
            >
                <span
                    className="min-w-0 flex-1 truncate text-[13.5px] font-semibold tracking-tight text-foreground"
                    title={table.name}
                >
                    {table.name}
                </span>
                <span className="grid shrink-0 items-center justify-items-end [@media(hover:none)]:flex [@media(hover:none)]:gap-1">
                    <span
                        className={cn(
                            'text-[11px] text-muted-foreground tabular-nums transition-opacity duration-150 [grid-area:1/1]',
                            !table.external &&
                                'group-focus-within:opacity-0 group-hover:opacity-0 [@media(hover:none)]:opacity-100',
                        )}
                        title={summaryTitle(table)}
                    >
                        {tableSummary(table)}
                    </span>
                    {!table.external && (
                        // Always there where there is nothing to hover with.
                        <span className="pointer-events-none flex opacity-0 transition-opacity duration-150 [grid-area:1/1] group-focus-within:pointer-events-auto group-focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100 [@media(hover:none)]:pointer-events-auto [@media(hover:none)]:opacity-100">
                            {jumps}
                        </span>
                    )}
                </span>
            </div>
            {(note || columns.length > 0 || indexes.length > 0) && (
                <div
                    data-tooltip-beside
                    className="group-data-[lod=far]/erd:invisible"
                    style={{ paddingBlock: BODY_PADDING }}
                >
                    {note && (
                        <p
                            className="truncate px-2.5 text-[10px] text-muted-foreground"
                            style={{ lineHeight: `${ROW_HEIGHT}px` }}
                        >
                            {note}
                        </p>
                    )}
                    {columns.map((column, row) => (
                        <Fragment key={column.name}>
                            {row === divider && (
                                <div className="flex items-center" style={{ height: DIVIDER_GAP }}>
                                    <div className="h-px w-full bg-foreground/12" />
                                </div>
                            )}
                            <ColumnRow
                                column={column}
                                prefs={prefs}
                                lit={lit.includes(column.name)}
                                table={id}
                                relation={keyOf.get(column.name)?.relation}
                                targetId={keyOf.get(column.name)?.id}
                                targetName={keyOf.get(column.name)?.name}
                            />
                        </Fragment>
                    ))}
                    {indexes.map((index) => (
                        <p
                            key={index.name}
                            title={index.name}
                            className="truncate px-2.5 font-mono text-[10px] text-muted-foreground"
                            style={{ lineHeight: `${ROW_HEIGHT}px` }}
                        >
                            {indexLabel(index)}
                        </p>
                    ))}
                </div>
            )}
            {/* Edges are drawn from the geometry; React Flow only asks that there be something to attach to. */}
            <Handle type="target" position={Position.Left} className="invisible" />
            <Handle type="source" position={Position.Right} className="invisible" />
        </>
    );
});

const TableCard = memo(function TableCard({ id, data, width, height }: NodeProps<TableNode>) {
    const emphasis = useEmphasis(id);
    const arrived = useArrival(id);
    const size = { width: width!, height: height! };
    // Only a card with height to spare says how many keys it holds.
    const keys = size.height > 100 ? data.foreignKeys.length : 0;
    return (
        <div
            data-table={data.table.name}
            data-emphasis={emphasis ?? undefined}
            style={size}
            className={cn(
                'group relative overflow-hidden rounded-lg border border-foreground/20 bg-(--erd-card) shadow-[0_1px_2px_rgb(0_0_0/0.08),0_6px_16px_-6px_rgb(0_0_0/0.18)] transition-[border-color,box-shadow] duration-180 motion-reduce:transition-none *:transition-opacity *:duration-180 motion-reduce:*:transition-none after:pointer-events-none after:absolute after:inset-0 after:rounded-[7px] after:shadow-[inset_0_1px_0_var(--erd-sheen)]',
                data.table.external && 'border-dashed',
                emphasis === 'focus' && 'border-info ring-2 ring-info/40',
                emphasis === 'near' && 'border-info/60',
            )}
        >
            <CardContent id={id} {...data} />
            {/* Zoomed far out, the name alone, held at a readable size on screen. */}
            <div
                aria-hidden
                className="absolute inset-0 hidden flex-col items-center justify-center bg-(--erd-card) px-2 text-center font-semibold tracking-tight text-foreground group-data-[lod=far]/erd:flex dark:bg-(--erd-header)"
                style={{
                    fontSize: `min(calc(13px / var(--erd-zoom, 1)), ${nameRoom(data.table.name, size, keys > 0)}px)`,
                }}
            >
                <span className="max-w-full leading-[1.15] break-words">
                    {words(data.table.name).map((word, index) => (
                        <Fragment key={index}>
                            {index > 0 && <wbr />}
                            {word}
                        </Fragment>
                    ))}
                </span>
                {keys > 0 && (
                    <span className="mt-1 text-[0.6em] leading-none font-medium text-muted-foreground">{keys} FK</span>
                )}
            </div>
            {arrived && <span aria-hidden className="erd-arrive pointer-events-none absolute inset-0 rounded-[7px]" />}
        </div>
    );
});

const rectOf = (node: { position: { x: number; y: number }; width?: number; height?: number }): Rect => ({
    ...node.position,
    width: node.width!,
    height: node.height!,
});

const spot = ({ x, y }: { x: number; y: number }) => `${x},${y}`;

/** Keeps what lit a line mounted while it fades. */
function useLinger(active: boolean) {
    const [shown, setShown] = useState(active);
    if (active && !shown) setShown(true);
    useEffect(() => {
        if (active) return;
        const timer = window.setTimeout(() => setShown(false), 260);
        return () => window.clearTimeout(timer);
    }, [active]);
    return shown;
}

/** One light up the line a jump followed. */
const SURGE_MS = 700;

/** Lights a line for as long as it is mounted; turned off, it fades first. */
function Lights({ on = true, ...light }: Pick<Light, 'd' | 'length' | 'dashed' | 'width' | 'rings'> & LightOptions) {
    const layer = useContext(Lighting);
    const { d, length, dashed, rings, width, until = 0, once } = light;
    const lit = useRef<Lit | null>(null);
    useEffect(() => {
        lit.current = layer?.add({ d, length, dashed, rings, once, width: 0, until: 0 }) ?? null;
        return () => lit.current?.remove();
    }, [layer, d, length, dashed, rings, once]);
    // After the one above, so a line just lit gets these too.
    useEffect(() => lit.current?.set({ width, until }), [width, until, d, length, dashed, rings, once]);
    useEffect(() => lit.current?.fade(!on), [on, d, length, dashed, rings, once]);
    return null;
}

type LightOptions = { until?: number; once?: number; on?: boolean };

/**
 * A line that stands out: it lights up from the end being looked at, then carries light from the foreign key
 * to the key it refers to. The lights are spaced from the parent's end, so those of a bundle meet in its trunk.
 */
function LitLine({
    id,
    route,
    strong,
    active,
    dashed,
}: {
    id: string;
    route: Pick<Route, 'solid' | 'stems'>;
    strong: boolean;
    active: boolean;
    dashed: boolean;
}) {
    const highlight = useContext(Highlight);
    // Settled when it lights up: looking on to the other end does not light it again.
    const [fromParent] = useState(() => highlight.fromParent(id));
    const sweep = { d: route.solid, pathLength: 1 };
    return (
        <g className="erd-lit" data-on={active} data-down={fromParent || undefined}>
            {strong && <path d={route.solid + route.stems} className="erd-casing" />}
            {dashed ? (
                <path d={route.solid} className="erd-core erd-dashed" />
            ) : (
                <path {...sweep} className="erd-core erd-sweep" />
            )}
        </g>
    );
}

const RelationLine = memo(function RelationLine({ id, source, target, data }: EdgeProps<RelationEdge>) {
    const parent = useInternalNode<TableNode>(source);
    const child = useInternalNode<TableNode>(target);
    const highlight = useContext(Highlight);
    const entering = useContext(Entering);
    const emphasis = useEmphasis(id);
    const arrived = useArrival(id);
    const drifting = useSyncExternalStore(highlight.subscribe, () => highlight.driftsAlong(id));
    const wire = useRef<SVGGElement>(null);
    const active = emphasis === 'near' || emphasis === 'focus';
    const lit = useLinger(active);
    // Only from the parent is all of a bundle lit, and so sure to have the line that carries on.
    const whole = useSyncExternalStore(highlight.subscribe, () => highlight.fromParent(id));
    // Drawn over the rest, without the stylesheet having to look through every line for the ones that are.
    useLayoutEffect(() => {
        const layer = wire.current?.ownerSVGElement;
        if (!layer) return;
        if (emphasis) layer.dataset.raise = emphasis;
        else delete layer.dataset.raise;
    });
    if (!parent || !child || !data) return null;
    const routed = !!data.route && data.from === spot(parent.position) && data.to === spot(child.position);
    // Before it is routed, and while a card is being dragged, a line takes a plain elbow.
    const from = rectOf(parent);
    const route = routed
        ? data.route!
        : draftRoute(from, source === target ? from : rectOf(child), data.route?.rows ?? data.rows, data.relation);
    const { line, solid, stems, ends, rings } = route;
    const dashed = !data.relation.required;
    // What a light runs along: the route under the marks too, from one card's edge to the other's.
    const light = () => {
        const { points, solid: path, rings: cut } = data.route!;
        const [first, last] = [points[0], points.at(-1)!];
        return {
            d: `M${first.x} ${first.y}L${path.slice(1)}L${last.x} ${last.y}`,
            length: lengthOf(points),
            dashed,
            rings: cut,
            // As `.erd-wire` widens it.
            width: emphasis === 'focus' ? 2.75 : emphasis === 'near' ? 2.25 : 1.75,
        };
    };
    return (
        <g
            ref={wire}
            fill="none"
            data-wire={id}
            data-relation={emphasis ?? 'idle'}
            data-entering={entering || undefined}
            className="erd-wire"
            style={
                {
                    '--erd-delay': `${data.delay}ms`,
                } as CSSProperties
            }
        >
            <title>{data.title}</title>
            <path d={line} className={cn('erd-rest', dashed && 'erd-dashed')} />
            {entering && !dashed && <path d={solid} pathLength={1} className="erd-draw" />}
            {lit && <LitLine id={id} route={route} strong={emphasis === 'focus'} active={active} dashed={dashed} />}
            <g className="erd-marks">
                <path d={stems} />
                <path d={ends} className="group-data-[lod=far]/erd:hidden" />
            </g>
            {/* Over the lights, which so pass behind them. */}
            <g className="erd-marks">
                {rings.map(({ x, y }, index) => (
                    <circle key={index} cx={x} cy={y} r={RING} className="group-data-[lod=far]/erd:hidden" />
                ))}
            </g>
            {/* Not while a card is moving: its line is only a draft then. */}
            {lit && routed && <Lights {...light()} until={whole ? data.trunk : 0} on={active} />}
            {drifting && routed && !emphasis && (
                <Lights {...light()} once={Math.min(DRIFT_MS, 900 + lengthOf(data.route!.points) * 2)} />
            )}
            {arrived && routed && <Lights {...light()} once={SURGE_MS} />}
            <path d={solid} stroke="transparent" strokeWidth={14} />
        </g>
    );
});

const nodeTypes = { table: TableCard };
const edgeTypes = { relation: RelationLine };
const FIT = { padding: 0.08, maxZoom: 1 };
const MIN_ZOOM = 0.03;
const PRO_OPTIONS = { hideAttribution: true };
/** Above the renderer switch in the same corner. */
const MINIMAP_STYLE = { width: 140, height: 90, marginBottom: 48 };
/** Past this many tables the diagram is drawn with WebGL2 unless chosen otherwise. */
const WEBGL_ABOVE = 300;
const RENDERER_KEY = 'studio-diagram-renderer';
const FLOW_STYLE = {
    '--xy-background-color': 'var(--erd-canvas)',
    '--xy-controls-button-background-color': 'var(--card)',
    '--xy-controls-button-background-color-hover': 'var(--accent)',
    '--xy-controls-button-color': 'var(--muted-foreground)',
    '--xy-controls-button-color-hover': 'var(--foreground)',
    '--xy-controls-button-border-color': 'var(--border)',
    '--xy-background-pattern-dots-color': 'color-mix(in srgb, var(--foreground) 16%, transparent)',
    '--xy-background-pattern-color': 'var(--xy-background-pattern-dots-color)',
} as CSSProperties;

/** A hidden canvas has no size, which React Flow reports as error 004; it measures again when shown. */
const onFlowError = (code: string, message: string) => {
    if (code !== '004') console.warn(message);
};

/** Past this many tables, gliding between arrangements stutters. */
const LARGE_SCHEMA = 60;
/** The wave in which lines draw in, and all the time they are given to. */
const WAVE_MS = 450;
const ENTER_MS = 1700;
/** The longest a drifting light takes, and how many can be under way. */
const DRIFT_MS = 2400;
/** Past this many tables, idle lights cost more frames than they are worth; hover and selection still light up. */
const AMBIENT_TABLES = 12;
/** How long the zoom rests before the canvas is restyled for it, in case its gesture's end goes unreported. */
const ZOOM_SETTLE = 160;
/** How many cards and lines an opening diagram mounts per frame. */
const CARDS_PER_FRAME = 6;
const LINES_PER_FRAME = 16;
/** How many routed lines are handed to the canvas per frame, so that no frame is long. */
const ROUTES_PER_FRAME = 40;
/** Below this zoom, rows are too small to read and cards show their name alone. */
const FAR_ZOOM = 0.45;
/** The diagram opens at least this close; a larger one opens on its busiest table. */
const OPEN_ZOOM = 0.75;
/** Below this, mounting cards as they scroll into view costs more than keeping them all. */
const VIRTUALIZE_ABOVE = 60;

const LAYOUT_ICONS = {
    LR: ArrowLeftRight,
    TB: ArrowDownUp,
    circle: CircleDashed,
    grid: LayoutGrid,
    cluster: Boxes,
};

const DEFAULTS: DiagramPrefs = {
    layout: 'LR',
    columns: 'keys',
    types: true,
    keys: true,
    indexes: false,
    nullability: true,
    hideUnrelated: false,
    minimap: true,
};

const TOGGLES: [keyof DiagramPrefs & ('types' | 'keys' | 'indexes' | 'nullability'), string][] = [
    ['types', 'Data types'],
    ['keys', 'Key icons'],
    ['indexes', 'Indexes'],
    ['nullability', 'Nullability (?)'],
];

function ViewOptions({
    prefs,
    scoped,
    onChange,
}: {
    prefs: DiagramPrefs;
    /** A scoped diagram shows what was asked for, related or not. */
    scoped: boolean;
    onChange: (next: Partial<DiagramPrefs>) => void;
}) {
    const row = (label: string, checked: boolean, change: (checked: boolean) => void) => (
        <div key={label} className="flex items-center justify-between gap-4 px-2.5 py-1">
            <span>{label}</span>
            <Switch aria-label={label} checked={checked} onCheckedChange={change} />
        </div>
    );
    return (
        <Popover>
            <PopoverTrigger
                render={
                    <Tool label="View options">
                        <SlidersHorizontal />
                    </Tool>
                }
            />
            <PopoverContent align="end" className="w-60 py-1.5 text-[13px]">
                <div className="px-2.5 pt-0.5 pb-1.5">
                    <p className="pb-1 text-xs text-muted-foreground">Columns</p>
                    <div role="radiogroup" aria-label="Columns" className="flex rounded-md bg-muted p-0.5">
                        {(['all', 'keys', 'none'] as const).map((mode) => (
                            <button
                                key={mode}
                                type="button"
                                role="radio"
                                aria-checked={prefs.columns === mode}
                                onClick={() => onChange({ columns: mode })}
                                className={cn(
                                    'h-6 flex-1 cursor-pointer rounded text-xs font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                                    prefs.columns === mode
                                        ? 'bg-card text-foreground shadow-sm'
                                        : 'text-muted-foreground',
                                )}
                            >
                                {mode === 'all' ? 'All' : mode === 'keys' ? 'Keys only' : 'None'}
                            </button>
                        ))}
                    </div>
                </div>
                {TOGGLES.map(([key, label]) => row(label, prefs[key], (checked) => onChange({ [key]: checked })))}
                {!scoped &&
                    row('Hide unrelated tables', prefs.hideUnrelated, (hideUnrelated) => onChange({ hideUnrelated }))}
                {row('Minimap', prefs.minimap, (minimap) => onChange({ minimap }))}
                <p className="mt-1 border-t border-border/60 px-2.5 pt-1.5 text-xs text-muted-foreground">
                    Fork: many. Bar: one. Circle: optional. Dashed line: nullable foreign key. ?: nullable.
                </p>
            </PopoverContent>
        </Popover>
    );
}

function Tool({ label, ...props }: React.ComponentProps<typeof Button> & { label: string }) {
    return (
        <Button
            variant="ghost"
            size="icon-sm"
            className="text-muted-foreground [&_svg]:size-3.5"
            aria-label={label}
            title={label}
            {...props}
        />
    );
}

function RelationCard(props: React.ComponentProps<typeof RelationDetails>) {
    return (
        <Panel position="top-center" className="!m-2 w-max max-w-[calc(100%-1rem)]">
            <RelationDetails {...props} />
        </Panel>
    );
}

interface CanvasProps {
    graph: SchemaGraph;
    prefs: DiagramPrefs;
    /** Where dragged places are kept; `null` keeps none. */
    positionsKey: string | null;
    /** Changes to throw away the dragged places. */
    arranged: number;
    /** A hidden canvas is kept, so returning to it lays nothing out again. */
    visible: boolean;
    /** Changes when the space around the canvas does. */
    expanded: boolean;
    flow: RefObject<ReactFlowInstance<TableNode, RelationEdge> | null>;
    viewport: RefObject<Viewport | null>;
    highlight: HighlightStore;
    onSelect: (id: string | null) => void;
    onOpen: (table: DiagramTable, view: TableView) => void;
}

const transformOf = (instance: ReactFlowInstance<TableNode, RelationEdge>): [number, number, number] => {
    const { x, y, zoom } = instance.getViewport();
    return [x, y, zoom];
};

/** Holds the node positions, so dragging re-renders the canvas alone and none of the studio around it. */
const DiagramCanvas = memo(function DiagramCanvas({
    graph,
    prefs,
    positionsKey,
    arranged,
    visible,
    expanded,
    flow,
    viewport,
    highlight,
    onSelect,
    onOpen,
}: CanvasProps) {
    const [nodes, setNodes, onNodesChange] = useNodesState<TableNode>([]);
    const [edges, setEdges] = useState<RelationEdge[]>([]);
    const [gliding, setGliding] = useState(false);
    const [entering, setEntering] = useState(true);
    const laidOut = useRef<string | null>(null);
    const container = useRef<HTMLDivElement>(null);
    const lastArranged = useRef(arranged);
    /** Where the cards rest; lines are routed from these, so only a finished move reroutes them. */
    const [placed, setPlaced] = useState<{ graph: SchemaGraph; shape: DiagramPrefs; rects: Map<string, Rect> } | null>(
        null,
    );
    const [picked, setPicked] = useState<string | null>(null);
    /** Whether every line is on the canvas, ready to be given its route. */
    const mounted = useRef(false);
    const [layoutJob] = useState(() => createJob());
    const [lights] = useState(() =>
        createLightLayer(() => (flow.current?.viewportInitialized ? transformOf(flow.current) : [0, 0, 1])),
    );
    const [routeJob] = useState(() => createJob());
    // Its card would otherwise stay as an unseen dialog, which holds Escape from the studio.
    if (!visible && picked !== null) setPicked(null);
    // Only what changes a table's size or place lays the diagram out again.
    const { layout, columns, types, keys, indexes, nullability } = prefs;
    const shape = useMemo<DiagramPrefs>(
        () => ({ ...DEFAULTS, layout, columns, types, keys, indexes, nullability }),
        [layout, columns, types, keys, indexes, nullability],
    );

    useEffect(() => {
        const slot = arrangement(shape);
        const positions: Positions = positionsKey === null ? {} : stored<Positions>(positionsKey);
        if (lastArranged.current !== arranged) {
            lastArranged.current = arranged;
            delete positions[slot];
            if (positionsKey !== null) store(positionsKey, positions);
        }
        const timers: number[] = [];
        let frame = 0;
        const apply = (rects: Map<string, Rect>) => {
            const instance = flow.current;
            // The canvas reports itself ready a beat after it mounts.
            if (!instance) {
                timers.push(window.setTimeout(() => apply(rects), 16));
                return;
            }
            const first = laidOut.current === null;
            // Glide between arrangements of the same canvas, not on the first one.
            const glide = !first && graph.tables.length <= LARGE_SCHEMA;
            laidOut.current = slot;
            const names = new Map(graph.tables.map((table) => [table.id, table.name]));
            const keysOf = new Map<string, string[]>();
            for (const relation of graph.relations) {
                const key = JSON.stringify([
                    relation.columns[0],
                    relation.id,
                    relation.parent,
                    names.get(relation.parent) ?? '',
                ]);
                const found = keysOf.get(relation.child);
                if (found) found.push(key);
                else keysOf.set(relation.child, [key]);
            }
            const next = graph.tables.map((table): TableNode => {
                const { x, y, width, height } = rects.get(table.id)!;
                return {
                    id: table.id,
                    type: 'table',
                    position: positions[slot]?.[table.id] ?? { x, y },
                    width,
                    height,
                    data: { table, prefs: shape, foreignKeys: keysOf.get(table.id) ?? [] },
                };
            });
            const resting = new Map(next.map((node) => [node.id, rectOf(node)]));

            // Aimed before the cards reach the canvas, so only those in view are ever mounted.
            let focus = { x: 0, y: 0 };
            const size = container.current;
            if (size?.clientWidth && !(first && viewport.current)) {
                const all = [...resting.values()];
                const left = Math.min(...all.map((rect) => rect.x));
                const top = Math.min(...all.map((rect) => rect.y));
                const bounds = {
                    x: left,
                    y: top,
                    width: Math.max(...all.map((rect) => rect.x + rect.width)) - left,
                    height: Math.max(...all.map((rect) => rect.y + rect.height)) - top,
                };
                const fit = getViewportForBounds(
                    bounds,
                    size.clientWidth,
                    size.clientHeight,
                    MIN_ZOOM,
                    FIT.maxZoom,
                    FIT.padding,
                );
                const duration = glide ? 250 : 0;
                if (fit.zoom >= OPEN_ZOOM) void instance.setViewport(fit, { duration });
                else {
                    // Too small to read whole: open close on the table most others meet at.
                    const links = adjacency(graph.tables, graph.relations);
                    const hub = next.reduce((best, node) =>
                        links.get(node.id)!.size > links.get(best.id)!.size ? node : best,
                    );
                    // Leaning toward its neighbours, so they share the view with it.
                    const centre = (node: TableNode) => node.position.x + node.width! / 2;
                    const around = next.filter((node) => links.get(hub.id)!.has(node.id));
                    const lean = around.reduce((sum, node) => sum + centre(node), 0) / (around.length || 1);
                    focus = {
                        x: (centre(hub) + (around.length ? lean : centre(hub))) / 2,
                        y: hub.position.y + hub.height! / 2,
                    };
                    void instance.setCenter(focus.x, focus.y, { zoom: OPEN_ZOOM + 0.05, duration });
                }
            }

            const rows = draftRows(graph, resting, shape);
            const lefts = graph.relations.map((relation) => resting.get(relation.parent)?.x ?? 0);
            const left = Math.min(...lefts);
            const across = Math.max(...lefts) - left || 1;
            setGliding(glide);
            // A wave of hundreds of lines drawing themselves in costs more frames than it is worth.
            setEntering(graph.tables.length <= LARGE_SCHEMA);
            const lines = graph.relations.map((relation, index): RelationEdge => ({
                id: relation.id,
                type: 'relation',
                source: relation.parent,
                target: relation.child,
                data: {
                    relation,
                    route: undefined,
                    rows: rows.get(relation.id)!,
                    from: '',
                    to: '',
                    title: relationTitle(relation, names),
                    trunk: 0,
                    delay: Math.round(((lefts[index] - left) / across) * WAVE_MS),
                },
            }));
            // Routed while the cards are still mounting.
            setPlaced({ graph, shape, rects: resting });
            const finish = () => {
                mounted.current = true;
                timers.push(
                    window.setTimeout(() => setGliding(false), 350),
                    window.setTimeout(() => setEntering(false), ENTER_MS),
                );
            };
            if (!first || graph.tables.length <= LARGE_SCHEMA) {
                setNodes(next);
                setEdges(lines);
                finish();
                return;
            }
            // Mounting a large schema at once would hold the page: cards nearest the view first, then the lines.
            const away = (node: TableNode) =>
                Math.hypot(node.position.x + node.width! / 2 - focus.x, node.position.y + node.height! / 2 - focus.y);
            const nearest = [...next].sort((a, b) => away(a) - away(b));
            const wanted = new Set<string>();
            let shown = 0;
            const mount = () => {
                if (wanted.size < nearest.length) {
                    for (const node of nearest.slice(wanted.size, wanted.size + CARDS_PER_FRAME)) wanted.add(node.id);
                    setNodes((before) => {
                        const kept = new Map(before.map((node) => [node.id, node]));
                        return next.filter((node) => wanted.has(node.id)).map((node) => kept.get(node.id) ?? node);
                    });
                } else {
                    shown += LINES_PER_FRAME;
                    setEdges(lines.slice(0, shown));
                    if (shown >= lines.length) return finish();
                }
                frame = requestAnimationFrame(mount);
            };
            mounted.current = false;
            setEdges([]);
            mount();
        };
        layoutJob.run({ kind: 'layout', graph, prefs: shape }, apply);
        return () => {
            layoutJob.stop();
            cancelAnimationFrame(frame);
            timers.forEach((timer) => window.clearTimeout(timer));
        };
    }, [graph, shape, arranged, positionsKey, flow, viewport, setNodes, layoutJob]);

    // Routing a large schema takes a while, so lines are elbows until it answers.
    useEffect(() => {
        if (!placed) return;
        const { rects } = placed;
        const at = (id: string) => (rects.has(id) ? spot(rects.get(id)!) : '');
        let frame = 0;
        routeJob.run({ kind: 'routes', graph: placed.graph, rects, prefs: placed.shape }, ({ routes, trunks }) => {
            let done = 0;
            const hand = () => {
                if (!mounted.current) {
                    frame = requestAnimationFrame(hand);
                    return;
                }
                const [start, end] = [done, (done += ROUTES_PER_FRAME)];
                setEdges((before) =>
                    before.map((edge, index) => {
                        if (index < start || index >= end) return edge;
                        const data = edge.data!;
                        const route = routes.get(edge.id);
                        const [from, to] = [at(edge.source), at(edge.target)];
                        const trunk = trunks.get(edge.id) ?? 0;
                        const same =
                            data.from === from &&
                            data.to === to &&
                            data.trunk === trunk &&
                            data.route?.line === route?.line &&
                            data.route?.stems === route?.stems &&
                            data.route?.ends === route?.ends;
                        return same ? edge : { ...edge, data: { ...data, route, from, to, trunk } };
                    }),
                );
                if (done < placed.graph.relations.length) frame = requestAnimationFrame(hand);
            };
            hand();
        });
        return () => {
            routeJob.stop();
            cancelAnimationFrame(frame);
        };
    }, [placed, routeJob]);

    const wasExpanded = useRef(expanded);
    useEffect(() => {
        if (wasExpanded.current === expanded) return;
        wasExpanded.current = expanded;
        if (!container.current?.clientWidth) return;
        const timer = window.setTimeout(() => void flow.current?.fitView({ ...FIT, duration: 200 }), 80);
        return () => window.clearTimeout(timer);
    }, [expanded, flow]);

    // At rest a few lines at a time carry a light, one setting out after another; more when all are in view.
    useEffect(() => {
        if (!visible || entering || graph.tables.length > AMBIENT_TABLES) return;
        if (window.matchMedia('(prefers-reduced-motion: reduce)').matches) return;
        let turn = 0;
        const timer = window.setInterval(() => {
            if (highlight.focusing()) return;
            const view = container.current?.getBoundingClientRect();
            if (!view || document.hidden) return;
            if (turn++ % 2 && container.current!.dataset.lod !== 'far') return;
            const idle = [...container.current!.querySelectorAll<SVGElement>('[data-relation=idle]')].filter((line) => {
                if (highlight.driftsAlong(line.dataset.wire!)) return false;
                const box = line.getBoundingClientRect();
                const wide = Math.min(box.right, view.right) - Math.max(box.left, view.left);
                const tall = Math.min(box.bottom, view.bottom) - Math.max(box.top, view.top);
                // Mostly in view, or its light would pass unseen.
                return wide > box.width * 0.7 && tall > box.height * 0.7;
            });
            const next = idle[Math.floor(Math.random() * idle.length)]?.dataset.wire;
            if (next) highlight.drift(next);
        }, DRIFT_MS / DRIFTING);
        return () => {
            window.clearInterval(timer);
            highlight.drift(null);
        };
    }, [visible, entering, graph, highlight]);

    const isolated = useMemo(() => {
        if (!placed || placed.graph !== graph) return null;
        const related = relatedIds(graph.relations);
        const loose = graph.tables.filter((table) => !related.has(table.id) && placed.rects.has(table.id));
        // Only the trees and the grid gather them in one place a heading can name.
        const gathered = shape.layout === 'LR' || shape.layout === 'TB';
        if (!gathered || !loose.length || loose.length === graph.tables.length) return null;
        const rects = loose.map((table) => placed.rects.get(table.id)!);
        return {
            count: loose.length,
            x: Math.min(...rects.map((rect) => rect.x)),
            y: Math.min(...rects.map((rect) => rect.y)),
        };
    }, [graph, placed, shape]);

    // What fades is named once on the container, so standing something out renders only that.
    useEffect(() => {
        const mark = () => {
            const element = container.current;
            const focusing = highlight.focusing();
            if (!element || element.dataset.focusing === (focusing ?? undefined)) return;
            if (focusing) element.dataset.focusing = focusing;
            else delete element.dataset.focusing;
        };
        mark();
        return highlight.subscribe(mark);
    }, [highlight]);

    // Zoom reaches the cards as CSS, so zooming never re-renders them. Every element inherits it, so the
    // canvas is restyled when a gesture ends, and during it only on crossing into or out of the far view.
    const settling = useRef<number | undefined>(undefined);
    const zoomed = useCallback((zoom: number, settled = true) => {
        const element = container.current;
        if (!element) return;
        window.clearTimeout(settling.current);
        const lod = zoom < FAR_ZOOM ? 'far' : 'near';
        const crossed = element.dataset.lod !== lod;
        if (crossed) element.dataset.lod = lod;
        const apply = () => {
            const value = String(Math.round(zoom * 50) / 50 || 0.02);
            if (element.style.getPropertyValue('--erd-zoom') !== value) element.style.setProperty('--erd-zoom', value);
        };
        if (settled || crossed) apply();
        else settling.current = window.setTimeout(apply, ZOOM_SETTLE);
    }, []);
    useEffect(() => () => window.clearTimeout(settling.current), []);

    const dismiss = useCallback(() => {
        setPicked(null);
        onSelect(null);
    }, [onSelect]);
    const relation = picked ? graph.relations.find((entry) => entry.id === picked) : undefined;
    const goTo = useCallback(
        (id: string, followed?: string) => {
            dismiss();
            onSelect(id);
            if (followed) highlight.arrive([id, followed]);
            void flow.current?.fitView({ nodes: [{ id }], maxZoom: 1, duration: PAN_MS });
        },
        [dismiss, onSelect, flow, highlight],
    );

    const remember = useCallback(
        (_: unknown, __: unknown, moved: TableNode[]) => {
            highlight.hold(false);
            const slot = arrangement(shape);
            if (positionsKey !== null) {
                const positions = stored<Positions>(positionsKey);
                positions[slot] = { ...positions[slot] };
                for (const node of moved) positions[slot][node.id] = node.position;
                store(positionsKey, positions);
            }
            setPlaced(
                (before) =>
                    before && {
                        ...before,
                        rects: new Map([...before.rects, ...moved.map((node) => [node.id, rectOf(node)] as const)]),
                    },
            );
        },
        [shape, positionsKey, highlight],
    );

    const onInit = useCallback(
        (instance: ReactFlowInstance<TableNode, RelationEdge>) => {
            flow.current = instance;
            zoomed(instance.getZoom());
        },
        [flow, zoomed],
    );
    const onMove = useCallback((_: unknown, next: Viewport) => zoomed(next.zoom, false), [zoomed]);
    const onMoveStart = useCallback(() => highlight.hold(true), [highlight]);
    const onMoveEnd = useCallback(
        (_: unknown, next: Viewport) => {
            zoomed(next.zoom);
            highlight.hold(false);
            viewport.current = next;
        },
        [zoomed, highlight, viewport],
    );
    const onNodeDragStart = useCallback(() => {
        setGliding(false);
        highlight.hold(true);
    }, [highlight]);
    const onNodeClick = useCallback(
        (_: unknown, node: TableNode) => {
            setPicked(null);
            onSelect(node.id);
        },
        [onSelect],
    );
    const onEdgeClick = useCallback(
        (_: unknown, edge: RelationEdge) => {
            setPicked(edge.id);
            onSelect(edge.id);
        },
        [onSelect],
    );
    const onNodeDoubleClick = useCallback(
        (_: unknown, node: TableNode) => {
            if (!node.data.table.external) onOpen(node.data.table, 'data');
        },
        [onOpen],
    );
    const onHover = useCallback((_: unknown, item: { id: string }) => highlight.hover(item.id), [highlight]);
    const onUnhover = useCallback(() => highlight.hover(null), [highlight]);

    return (
        <Highlight.Provider value={highlight}>
            <OpenTable.Provider value={onOpen}>
                <GoToTable.Provider value={goTo}>
                    <Entering.Provider value={entering}>
                        <Lighting.Provider value={lights}>
                            <div
                                ref={container}
                                data-large={graph.tables.length > LARGE_SCHEMA || undefined}
                                className={cn('erd-canvas group/erd size-full', DIAGRAM_COLORS)}
                                onKeyDown={(event) => {
                                    if (event.key === 'Escape') dismiss();
                                }}
                            >
                                <ReactFlow<TableNode, RelationEdge>
                                    nodes={nodes}
                                    edges={edges}
                                    nodeTypes={nodeTypes}
                                    edgeTypes={edgeTypes}
                                    onNodesChange={onNodesChange}
                                    onInit={onInit}
                                    onMove={onMove}
                                    defaultViewport={viewport.current ?? undefined}
                                    onMoveStart={onMoveStart}
                                    onMoveEnd={onMoveEnd}
                                    onNodeDragStart={onNodeDragStart}
                                    onNodeDragStop={remember}
                                    onNodeClick={onNodeClick}
                                    onEdgeClick={onEdgeClick}
                                    onEdgeMouseEnter={onHover}
                                    onEdgeMouseLeave={onUnhover}
                                    onNodeDoubleClick={onNodeDoubleClick}
                                    onNodeMouseEnter={onHover}
                                    onNodeMouseLeave={onUnhover}
                                    onPaneClick={dismiss}
                                    onError={onFlowError}
                                    nodesConnectable={false}
                                    selectNodesOnDrag={false}
                                    zoomOnDoubleClick={false}
                                    onlyRenderVisibleElements={graph.tables.length > VIRTUALIZE_ABOVE}
                                    minZoom={MIN_ZOOM}
                                    maxZoom={2}
                                    proOptions={PRO_OPTIONS}
                                    className={cn(
                                        '[&_.react-flow\\_\\_controls]:overflow-hidden [&_.react-flow\\_\\_controls]:rounded-lg [&_.react-flow\\_\\_node:focus-visible>div]:ring-2 [&_.react-flow\\_\\_node:focus-visible>div]:ring-info',
                                        gliding &&
                                            '[&_.react-flow\\_\\_node]:transition-transform [&_.react-flow\\_\\_node]:duration-250 motion-reduce:[&_.react-flow\\_\\_node]:transition-none',
                                    )}
                                    style={FLOW_STYLE}
                                >
                                    <Background gap={24} />
                                    <canvas
                                        ref={lights.attach}
                                        aria-hidden
                                        className="erd-lights absolute inset-0 z-4 size-full"
                                    />
                                    <Controls position="bottom-left" showInteractive={false} fitViewOptions={FIT} />
                                    {isolated && (
                                        <ViewportPortal>
                                            <p
                                                className="absolute bottom-0 left-0 font-semibold whitespace-nowrap text-muted-foreground"
                                                style={{
                                                    fontSize: 'min(calc(12px / var(--erd-zoom, 1)), 36px)',
                                                    transform: `translate(${isolated.x}px, ${isolated.y - 10}px)`,
                                                }}
                                            >
                                                No relations ({isolated.count})
                                            </p>
                                        </ViewportPortal>
                                    )}
                                    {relation && (
                                        <RelationCard
                                            graph={graph}
                                            relation={relation}
                                            onClose={dismiss}
                                            onGo={(id) => goTo(id)}
                                        />
                                    )}
                                    {prefs.minimap && (
                                        <MiniMap
                                            pannable
                                            zoomable
                                            ariaLabel="Diagram minimap"
                                            position="bottom-right"
                                            style={MINIMAP_STYLE}
                                            className="overflow-hidden rounded-lg border border-border max-sm:hidden"
                                            bgColor="var(--card)"
                                            maskColor="color-mix(in srgb, var(--foreground) 10%, transparent)"
                                            nodeColor="color-mix(in srgb, var(--foreground) 40%, transparent)"
                                        />
                                    )}
                                </ReactFlow>
                            </div>
                        </Lighting.Provider>
                    </Entering.Provider>
                </GoToTable.Provider>
            </OpenTable.Provider>
        </Highlight.Provider>
    );
});

/** Temporary, while the WebGL2 renderer is being tried out. */
function RendererSwitch({ webgl, onChoose }: { webgl: boolean; onChoose: (use: 'flow' | 'webgl') => void }) {
    return (
        <div
            role="radiogroup"
            aria-label="Diagram renderer (test)"
            className="absolute right-3 bottom-3 z-10 flex rounded-lg border border-border bg-popover p-0.5 text-xs shadow-lg"
        >
            {(['flow', 'webgl'] as const).map((use) => (
                <button
                    key={use}
                    type="button"
                    role="radio"
                    aria-checked={webgl === (use === 'webgl')}
                    onClick={() => onChoose(use)}
                    className={cn(
                        'h-6 cursor-pointer rounded-md px-2 font-medium outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                        webgl === (use === 'webgl') ? 'bg-accent text-foreground' : 'text-muted-foreground',
                    )}
                >
                    {use === 'flow' ? 'React Flow' : 'WebGL2'}
                </button>
            ))}
        </div>
    );
}

export interface DiagramSubset {
    tables: StudioItem[];
    /** Also shows the tables one foreign key away. */
    related: boolean;
}

const findTable = (graph: SchemaGraph, item: StudioItem) =>
    graph.tables.find(
        (entry) => entry.name === item.name && (!item.schema || !entry.schema || entry.schema === item.schema),
    );

export interface DiagramProps {
    engine: StudioEngine;
    /** Names the database, for remembered preferences and exported files. */
    scope: string;
    name: string;
    read: StudioRead;
    /** A hidden diagram keeps its state but neither loads nor measures. */
    visible: boolean;
    /** Changes whenever the schema may have. */
    version: number;
    /** A table picked in the explorer. */
    focus: { item: StudioItem; at: number } | null;
    /** The tables to draw instead of the whole schema. */
    subset: DiagramSubset | null;
    onSubset: (next: DiagramSubset | null) => void;
    onOpen: (item: StudioItem, view: TableView) => void;
    /** Whether the studio fills the window. */
    expanded: boolean;
}

export const StudioDiagramPanel = memo(function StudioDiagramPanel({
    engine,
    scope,
    name,
    read,
    visible,
    version,
    focus,
    subset,
    onSubset,
    onOpen,
    expanded,
}: DiagramProps) {
    const storageKey = `studio-diagram:${scope}`;
    const [saved, setSaved] = useState(() => stored<Partial<DiagramPrefs>>(storageKey));
    const [reloads, setReloads] = useState(0);
    const wanted = `${version}:${reloads}`;
    const { graph, error, loading, progress, current } = useSchemaGraph(engine, read, visible, wanted);

    const prefs = useMemo<DiagramPrefs>(() => ({ ...DEFAULTS, ...saved }), [saved]);
    const change = (next: Partial<DiagramPrefs>) => {
        const merged = { ...saved, ...next };
        setSaved(merged);
        store(storageKey, merged);
    };

    const seeds = useMemo(() => {
        if (!graph || !subset) return null;
        return new Set(subset.tables.flatMap((item) => findTable(graph, item)?.id ?? []));
    }, [graph, subset]);

    const shown = useMemo<SchemaGraph | null>(() => {
        if (!graph) return null;
        if (seeds) return scopedGraph(graph, seeds, subset!.related);
        if (!prefs.hideUnrelated) return graph;
        const related = relatedIds(graph.relations);
        return { ...graph, tables: graph.tables.filter((table) => related.has(table.id)) };
    }, [graph, seeds, subset, prefs.hideUnrelated]);

    // Only a graph that is up to date can say a table is not in it.
    useEffect(() => {
        if (!subset || !seeds || seeds.size || current !== wanted) return;
        toast.info(`${subset.tables.map((item) => item.name).join(', ')} is not in the diagram.`);
        onSubset(null);
    }, [subset, seeds, current, wanted, onSubset]);

    const flow = useRef<ReactFlowInstance<TableNode, RelationEdge> | null>(null);
    const drawnOnCanvas = useRef<DiagramHandle | null>(null);
    const [choice, setChoice] = useState(() => stored<{ use?: 'flow' | 'webgl' }>(RENDERER_KEY).use);
    const webgl = choice ? choice === 'webgl' : (shown?.tables.length ?? 0) > WEBGL_ABOVE;
    const choose = (use: 'flow' | 'webgl') => {
        setChoice(use);
        store(RENDERER_KEY, { use });
    };
    const canvas = useRef<HTMLDivElement>(null);
    // Each scope starts from its own fit, not the last one's pan and zoom.
    const viewport = useMemo<{ current: Viewport | null; subset: DiagramSubset | null }>(
        () => ({ current: null, subset }),
        [subset],
    );
    const [arranged, setArranged] = useState(0);
    const [highlight] = useState(createHighlightStore);
    const [drawn, setDrawn] = useState(false);
    if (visible && !drawn) setDrawn(true);
    useEffect(() => highlight.graph(shown), [highlight, shown]);

    const [search, setSearch] = useState('');
    const term = search.trim().toLowerCase();
    const matches = useMemo(
        () => (term ? (shown?.tables.filter((table) => table.name.toLowerCase().includes(term)) ?? []) : []),
        [shown, term],
    );
    const cursor = useRef(0);

    const centre = useCallback((ids: string[]) => {
        if (!ids.length) return;
        drawnOnCanvas.current?.focus(ids);
        void flow.current?.fitView({
            nodes: ids.map((id) => ({ id })),
            padding: 0.2,
            maxZoom: 1,
            duration: 250,
        });
    }, []);

    useEffect(() => {
        highlight.match(term ? new Set(matches.map((table) => table.id)) : null);
    }, [highlight, term, matches]);

    useEffect(() => {
        cursor.current = -1;
        const timer = window.setTimeout(() => centre(matches.map((table) => table.id)), 200);
        return () => window.clearTimeout(timer);
    }, [matches, centre]);

    const handledFocus = useRef(0);
    useEffect(() => {
        if (!focus || !shown || handledFocus.current === focus.at) return;
        handledFocus.current = focus.at;
        const { item } = focus;
        const table = findTable(shown, item);
        if (table) {
            highlight.select(table.id);
            centre([table.id]);
            return;
        }
        if (graph && findTable(graph, item)) onSubset({ tables: [item], related: true });
        else toast.info(`${item.name} is not in the diagram.`);
    }, [focus, graph, shown, centre, highlight, onSubset]);

    const open = useCallback(
        (table: DiagramTable, view: TableView) => onOpen({ name: table.name, schema: table.schema }, view),
        [onOpen],
    );

    const save = (format: 'svg' | 'png') => {
        if (!shown) return;
        const rects =
            drawnOnCanvas.current?.rects() ?? new Map(flow.current?.getNodes().map((node) => [node.id, rectOf(node)]));
        const theme = canvas.current?.querySelector('[data-lod]');
        if (!rects.size || !theme) return;
        exportDiagram(format, `${name}-schema`, shown, rects, prefs, theme).catch((failure: unknown) =>
            toast.error(failure instanceof Error ? failure.message : 'The export failed.'),
        );
    };

    const empty = !shown?.tables.length;
    const LayoutIcon = LAYOUT_ICONS[prefs.layout];
    const notice = graph?.truncated
        ? 'The schema is too large to read at once, so this diagram is incomplete.'
        : seeds?.size && !shown?.relations.length
          ? 'No foreign keys between these tables.'
          : !subset && graph && graph.tables.length > 0 && graph.relations.length === 0
            ? 'No foreign keys are declared, so tables have no relations to draw.'
            : null;
    const extra = seeds && shown ? shown.tables.length - seeds.size : 0;
    const scopeLabel =
        seeds && subset
            ? [
                  seeds.size === 1
                      ? subset.tables.find((item) => graph && findTable(graph, item))?.name
                      : `${seeds.size} selected${subset.related ? '' : ' tables'}`,
                  extra > 0 && `${extra} related`,
              ]
                  .filter(Boolean)
                  .join(' + ')
            : null;

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <ViewToolbar
                show={visible}
                actions={
                    <>
                        <Tool
                            label={prefs.columns === 'all' ? 'Show key columns only' : 'Show all columns'}
                            aria-pressed={prefs.columns === 'all'}
                            disabled={empty}
                            className={cn(
                                '[&_svg]:size-3.5',
                                prefs.columns === 'all' ? 'bg-accent text-foreground' : 'text-muted-foreground',
                            )}
                            onClick={() => change({ columns: prefs.columns === 'all' ? 'keys' : 'all' })}
                        >
                            <Columns3 />
                        </Tool>
                        <DropdownMenu>
                            <DropdownMenuTrigger
                                disabled={empty}
                                render={
                                    <Tool label={`Layout: ${LAYOUTS[prefs.layout]}`}>
                                        <LayoutIcon />
                                    </Tool>
                                }
                            />
                            <DropdownMenuContent align="end" className="min-w-48">
                                {(Object.keys(LAYOUTS) as Layout[]).map((layout) => {
                                    const Icon = LAYOUT_ICONS[layout];
                                    return (
                                        <Fragment key={layout}>
                                            {layout === 'circle' && <DropdownMenuSeparator />}
                                            <DropdownMenuItem
                                                role="menuitemradio"
                                                aria-checked={prefs.layout === layout}
                                                onClick={() => change({ layout })}
                                            >
                                                <Icon />
                                                {LAYOUTS[layout]}
                                                {prefs.layout === layout && <Check className="ml-auto" />}
                                            </DropdownMenuItem>
                                        </Fragment>
                                    );
                                })}
                                <DropdownMenuSeparator />
                                <DropdownMenuItem onClick={() => setArranged((count) => count + 1)}>
                                    <Wand2 />
                                    Auto-arrange
                                </DropdownMenuItem>
                            </DropdownMenuContent>
                        </DropdownMenu>
                        <ViewOptions prefs={prefs} scoped={subset !== null} onChange={change} />
                        <DropdownMenu>
                            <DropdownMenuTrigger
                                disabled={empty}
                                render={
                                    <Tool label="Export diagram">
                                        <Download />
                                    </Tool>
                                }
                            />
                            <DropdownMenuContent align="end" className="min-w-40">
                                <DropdownMenuItem onClick={() => save('svg')}>
                                    <FileCode2 />
                                    Export as SVG
                                </DropdownMenuItem>
                                <DropdownMenuItem onClick={() => save('png')}>
                                    <ImageIcon />
                                    Export as PNG
                                </DropdownMenuItem>
                            </DropdownMenuContent>
                        </DropdownMenu>
                        <Tool label="Reload schema" disabled={loading} onClick={() => setReloads((count) => count + 1)}>
                            <RefreshCw className={cn(loading && 'animate-spin')} />
                        </Tool>
                    </>
                }
            >
                <div className="relative min-w-28 flex-1 @3xl/bar:max-w-56">
                    <Search className="pointer-events-none absolute top-1/2 left-2 size-3 -translate-y-1/2" />
                    <input
                        data-diagram-search
                        value={search}
                        onChange={(event) => setSearch(event.target.value)}
                        onKeyDown={(event) => {
                            if (event.key === 'Escape') setSearch('');
                            if (event.key !== 'Enter' || !matches.length) return;
                            cursor.current = (cursor.current + 1) % matches.length;
                            centre([matches[cursor.current].id]);
                        }}
                        aria-label="Find tables"
                        placeholder="Find tables…"
                        className={cn(
                            'h-7 w-full rounded-md border border-border/60 bg-card pl-7 text-xs text-foreground outline-none placeholder:text-muted-foreground focus-visible:ring-2 focus-visible:ring-ring/50',
                            // Room for the match count and the clear button, only once there is something to count.
                            search ? 'pr-16' : 'pr-1.5',
                        )}
                    />
                    {shown && term && (
                        <span role="status" className="pointer-events-none absolute top-1/2 right-6 -translate-y-1/2">
                            {matches.length}/{shown.tables.length}
                        </span>
                    )}
                    {search && (
                        <button
                            type="button"
                            aria-label="Clear search"
                            title="Clear search"
                            onClick={() => setSearch('')}
                            className="absolute top-1/2 right-1.5 -translate-y-1/2 cursor-pointer hover:text-foreground"
                        >
                            <X className="size-3" />
                        </button>
                    )}
                </div>
                {shown && (
                    <span className="shrink-0 @max-5xl/bar:hidden">
                        {shown.tables.length} {shown.tables.length === 1 ? 'table' : 'tables'} ·{' '}
                        {shown.relations.length} {shown.relations.length === 1 ? 'relation' : 'relations'}
                    </span>
                )}
            </ViewToolbar>
            {subset && scopeLabel && (
                <div className="flex shrink-0 items-center gap-3 border-b border-border/60 px-3 py-1 text-xs">
                    <span role="status" className="min-w-0 flex-1 truncate font-medium" title={scopeLabel}>
                        {scopeLabel}
                    </span>
                    <label className="flex shrink-0 cursor-pointer items-center gap-2 text-muted-foreground">
                        Include related tables
                        <Switch
                            aria-label="Include related tables"
                            checked={subset.related}
                            onCheckedChange={(related) => onSubset({ ...subset, related })}
                        />
                    </label>
                    <Tool label="Show full diagram" onClick={() => onSubset(null)}>
                        <X />
                    </Tool>
                </div>
            )}
            {notice && (
                <p className="flex shrink-0 items-center gap-2 border-b border-border/60 px-3 py-1 text-xs text-muted-foreground">
                    <TriangleAlert className="size-3.5 shrink-0 text-warning" />
                    {notice}
                </p>
            )}
            <div ref={canvas} className="relative min-h-0 flex-1">
                {error ? (
                    <div role="alert" className="flex flex-col items-center gap-3 px-4 py-12 text-center">
                        <TriangleAlert className="size-6 text-warning" />
                        <p className="max-w-lg text-xs break-words text-foreground">{error}</p>
                        <Button size="sm" variant="outline" onClick={() => setReloads((count) => count + 1)}>
                            Try again
                        </Button>
                    </div>
                ) : !graph ? (
                    <div role="status" className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
                        <Loader2 className="size-4 animate-spin" />
                        {schemaProgressLabel(progress)}
                    </div>
                ) : empty ? (
                    <TableEmpty
                        className="h-full rounded-none border-0 py-8"
                        icon={<Workflow className="size-6" />}
                        title={graph.tables.length ? 'No related tables' : 'No tables yet'}
                        hint={
                            graph.tables.length
                                ? 'Every table is hidden as unrelated. Turn that off in view options.'
                                : 'Create a table and reload the schema.'
                        }
                    />
                ) : (
                    drawn &&
                    (webgl ? (
                        <WebGLDiagram
                            handle={drawnOnCanvas}
                            graph={shown!}
                            prefs={prefs}
                            positionsKey={subset ? null : `${storageKey}:positions`}
                            arranged={arranged}
                            expanded={expanded}
                            viewport={viewport}
                            highlight={highlight}
                            onSelect={highlight.select}
                            onOpen={open}
                        />
                    ) : (
                        <DiagramCanvas
                            visible={visible}
                            graph={shown!}
                            prefs={prefs}
                            positionsKey={subset ? null : `${storageKey}:positions`}
                            arranged={arranged}
                            expanded={expanded}
                            flow={flow}
                            viewport={viewport}
                            highlight={highlight}
                            onSelect={highlight.select}
                            onOpen={open}
                        />
                    ))
                )}
                {drawn && !empty && !error && <RendererSwitch webgl={webgl} onChoose={choose} />}
            </div>
        </div>
    );
});
