import { Link } from '@inertiajs/react';
import {
    Background,
    BackgroundVariant,
    BaseEdge,
    ControlButton,
    Controls,
    type Edge,
    type EdgeProps,
    getBezierPath,
    Handle,
    MarkerType,
    type Node,
    type NodeProps,
    type OnNodesChange,
    Position,
    ReactFlow,
    ReactFlowProvider,
    useInternalNode,
    useReactFlow,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import { Globe, LayoutGrid } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/utils';
import { CANVAS_CLS, CANVAS_VARS, NODE_SHADOW } from '../shared/canvasTheme';
import type { LiveContainer } from '../shared/liveContainers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { TONE_DOT } from '../services/serviceStatus';
import { type ServiceCardData, type ServiceCardItem, type ServiceCardServer, useServiceMenu } from './ServiceCard';
import { ServiceLinkDialog } from './ServiceLinkDialog';
import { type ServiceSummary, summarizeService } from './serviceSummary';

const NODE_WIDTH = 288;
const NODE_HEIGHT = 102;
/** Between cards that are not linked. */
const GAP_X = 96;
const GAP_Y = 56;
/** Between linked columns, long enough for an arrow to read. */
const LINK_GAP = 132;
const GROUP_GAP_X = 180;
const SECTION_GAP = 112;
/** The default layout adds columns only while the cards stay readable at this zoom. */
const READABLE_ZOOM = 0.45;
/** How far a drag dot sticks out of a card's side. */
const DOT_RADIUS = 6;
const FIT = { padding: 0.18, minZoom: 0.2, maxZoom: 1 };
/** The hit area stays finger-sized while the dot itself stays small. */
const HANDLE =
    '!size-3 !border-2 !border-card !bg-muted-foreground after:absolute after:-inset-2.5 [&.valid]:!bg-foreground';

type ServiceActions = {
    onOpenLogs: (service: ServiceCardItem) => void;
    onOpenTerminal: (service: ServiceCardData) => void;
};

type ServiceNode = Node<{ service: ServiceCardItem; summary: ServiceSummary } & ServiceActions, 'service'>;

export interface ProjectDependency {
    source_service_id: number;
    target_service_id: number;
    env_key: string;
}

function ProjectServiceNode({ data: { service, summary, onOpenLogs, onOpenTerminal } }: NodeProps<ServiceNode>) {
    const menu = useServiceMenu({ service, onOpenLogs, onOpenTerminal });
    const detail = service.domain || summary.source;
    // The registry or owner would push the image or repository name out of view.
    const shortDetail = service.domain || summary.source.replace(/^\S*\//, '');
    return (
        <>
            <div
                onContextMenu={menu.openAtPointer}
                className={cn(
                    'relative rounded-xl border border-border bg-card transition-[translate,border-color] duration-150 ease-out hover:-translate-y-0.5 hover:border-muted-foreground/50 has-[a:focus-visible]:border-ring has-[a:focus-visible]:ring-2 has-[a:focus-visible]:ring-ring/50 motion-reduce:transition-none motion-reduce:hover:translate-y-0',
                    NODE_SHADOW,
                )}
                style={{ width: NODE_WIDTH, height: NODE_HEIGHT }}
            >
                <Link
                    href={`/services/${service.id}`}
                    aria-label={`Open ${service.name}, ${summary.status}`}
                    className="flex size-full flex-col overflow-hidden rounded-[11px] text-left outline-none"
                >
                    <span className="flex min-w-0 flex-1 items-center gap-3 pr-10 pl-3.5">
                        <ServiceIcon service={service} className="size-8 shrink-0" />
                        <span className="min-w-0 flex-1">
                            <span
                                className="block truncate text-sm leading-5 font-semibold text-foreground"
                                title={service.name}
                            >
                                {service.name}
                            </span>
                            <span className="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs leading-4 text-muted-foreground">
                                <span
                                    className={cn('size-1.5 shrink-0 rounded-full', TONE_DOT[summary.tone])}
                                    aria-hidden
                                />
                                <span className="shrink-0 text-foreground/80 capitalize">{summary.status}</span>
                                <span aria-hidden>·</span>
                                <span className="truncate first-letter:uppercase">{summary.typeLabel}</span>
                            </span>
                        </span>
                    </span>
                    <span className="flex h-[30px] shrink-0 items-center gap-1.5 border-t border-border bg-muted/50 px-3.5 text-[11px] font-semibold text-foreground">
                        <span className="max-w-1/2 shrink-0 truncate" title={summary.serverName ?? undefined}>
                            {summary.serverName ?? 'Unassigned'}
                        </span>
                        {detail && (
                            <span
                                className="ml-auto flex min-w-0 items-center gap-1.5 pl-2 text-[10.5px] font-semibold text-muted-foreground"
                                title={detail}
                            >
                                {service.domain && <Globe className="size-3 shrink-0" aria-hidden />}
                                <span className="truncate">{shortDetail}</span>
                            </span>
                        )}
                    </span>
                </Link>
                <div className="absolute top-2 right-2.5">{menu.trigger}</div>
            </div>
            {menu.overlays}
            {/* Drag from the right dot to what the service uses; DependencyEdge picks the sides it draws from. */}
            <Handle
                type="target"
                position={Position.Left}
                className={HANDLE}
                aria-label={`Link another service to ${service.name}`}
            />
            <Handle
                type="source"
                position={Position.Right}
                className={HANDLE}
                aria-label={`Link ${service.name} to another service`}
            />
        </>
    );
}

type Positions = Record<string, { x: number; y: number }>;

function loadPositions(key: string): Positions {
    try {
        return JSON.parse(localStorage.getItem(key) ?? '{}') as Positions;
    } catch {
        return {};
    }
}

type Relation = { source: string; target: string };

/** Services that reach each other through any chain of links, in the order the services are listed. */
function linkedGroups(ids: string[], links: Relation[]): string[][] {
    const seen = new Set<string>();
    return ids.flatMap((id) => {
        if (seen.has(id)) return [];
        seen.add(id);
        const group = [id];
        for (const member of group) {
            for (const { source, target } of links) {
                const other = source === member ? target : target === member ? source : null;
                if (other === null || seen.has(other)) continue;
                seen.add(other);
                group.push(other);
            }
        }
        return group.length > 1 ? [group] : [];
    });
}

/** Lays one group out left to right, each service one column before what it uses. */
function arrangeGroup(group: string[], links: Relation[]) {
    const inside = links.filter(({ source }) => group.includes(source));
    // Dropping the link that closes a cycle leaves an order every other link points forward in.
    const order: string[] = [];
    const forward: Relation[] = [];
    const state = new Map<string, 'open' | 'done'>();
    const visit = (id: string) => {
        state.set(id, 'open');
        for (const link of inside) {
            if (link.source !== id || state.get(link.target) === 'open') continue;
            forward.push(link);
            if (!state.has(link.target)) visit(link.target);
        }
        state.set(id, 'done');
        order.unshift(id);
    };
    for (const id of group) if (!state.has(id)) visit(id);

    const depth = new Map(order.map((id) => [id, 0]));
    for (const id of order) {
        for (const { source, target } of forward) {
            if (source === id) depth.set(target, Math.max(depth.get(target)!, depth.get(id)! + 1));
        }
    }
    // Whatever uses nothing else lines up in the last column, and each source sits next to what it uses.
    const last = Math.max(...depth.values());
    for (const id of group) {
        if (!forward.some((link) => link.source === id)) depth.set(id, last);
    }
    for (const id of group) {
        if (forward.some((link) => link.target === id)) continue;
        const targets = forward.filter((link) => link.source === id).map((link) => depth.get(link.target)!);
        if (targets.length > 0) depth.set(id, Math.min(...targets) - 1);
    }

    // A link that skips a column holds an empty slot there, so its arrow does not run through a card.
    const columns: string[][] = Array.from({ length: Math.max(...depth.values()) + 1 }, () => []);
    for (const id of group) columns[depth.get(id)!].push(id);
    const parents = new Map<string, string[]>(group.map((id) => [id, []]));
    let skips = false;
    for (const { source, target } of forward) {
        let previous = source;
        for (let column = depth.get(source)! + 1; column < depth.get(target)!; column++) {
            const slot = `${source}>${target}@${column}`;
            columns[column].unshift(slot);
            parents.set(slot, [previous]);
            previous = slot;
            skips = true;
        }
        parents.get(target)!.push(previous);
    }

    const row = new Map<string, number>();
    for (const column of columns) {
        const wanted = (id: string) => {
            // A card at the end of a held slot takes its row, which keeps that long arrow straight.
            const slot = parents.get(id)!.find((parent) => parent.includes('>'));
            if (slot) return row.get(slot)!;
            const rows = parents.get(id)!.map((parent) => row.get(parent)!);
            return rows.reduce((sum, value) => sum + value, 0) / (rows.length || 1);
        };
        column.sort((a, b) => wanted(a) - wanted(b)).forEach((id, index) => row.set(id, index));
    }

    const rows = Math.max(...columns.map((column) => column.length));
    const positions: Positions = {};
    columns.forEach((column, x) => {
        // Centring would move a held slot out of line with the arrow it was kept for.
        const offset = skips ? 0 : (rows - column.length) / 2;
        for (const id of column) {
            if (!group.includes(id)) continue;
            positions[id] = { x: x * (NODE_WIDTH + LINK_GAP), y: (row.get(id)! + offset) * (NODE_HEIGHT + GAP_Y) };
        }
    });
    return {
        positions,
        width: columns.length * (NODE_WIDTH + LINK_GAP) - LINK_GAP,
        height: rows * (NODE_HEIGHT + GAP_Y) - GAP_Y,
    };
}

/** Linked groups first, then everything that stands alone in a grid underneath. */
function autoLayout(ids: string[], links: Relation[], canvasWidth: number): Positions {
    const groups = linkedGroups(ids, links);
    const linked = new Set(groups.flat());
    const alone = ids.filter((id) => !linked.has(id));
    const fitting = Math.floor((canvasWidth / READABLE_ZOOM + GAP_X) / (NODE_WIDTH + GAP_X));
    const columns = Math.max(1, Math.min(fitting, Math.ceil(Math.sqrt(alone.length * 1.6))));
    const gridWidth = columns * (NODE_WIDTH + GAP_X) - GAP_X;
    const arranged = groups.map((group) => arrangeGroup(group, links));
    const shelfWidth = Math.max(gridWidth, ...arranged.map((group) => group.width));

    const positions: Positions = {};
    let [x, y, shelfHeight] = [0, 0, 0];
    for (const group of arranged) {
        if (x > 0 && x + group.width > shelfWidth) {
            [x, y, shelfHeight] = [0, y + shelfHeight + GAP_Y, 0];
        }
        for (const [id, at] of Object.entries(group.positions)) positions[id] = { x: x + at.x, y: y + at.y };
        x += group.width + GROUP_GAP_X;
        shelfHeight = Math.max(shelfHeight, group.height);
    }
    const top = arranged.length > 0 ? y + shelfHeight + SECTION_GAP : 0;
    alone.forEach((id, index) => {
        positions[id] = {
            x: (index % columns) * (NODE_WIDTH + GAP_X),
            y: top + Math.floor(index / columns) * (NODE_HEIGHT + GAP_Y),
        };
    });
    return positions;
}

/** Joins the facing sides of two cards, so an arrow stays short wherever they are dragged. */
function DependencyEdge({ source, target, markerEnd, style }: EdgeProps) {
    const from = useInternalNode(source)?.internals.positionAbsolute;
    const to = useInternalNode(target)?.internals.positionAbsolute;
    if (!from || !to) return null;

    const [dx, dy] = [to.x - from.x, to.y - from.y];
    const sideways = Math.abs(dx) > NODE_WIDTH;
    const anchor = ({ x, y }: { x: number; y: number }, forward: boolean) =>
        sideways
            ? {
                  x: x + (forward ? NODE_WIDTH + DOT_RADIUS : -DOT_RADIUS),
                  y: y + NODE_HEIGHT / 2,
                  position: forward ? Position.Right : Position.Left,
              }
            : {
                  x: x + NODE_WIDTH / 2,
                  y: y + (forward ? NODE_HEIGHT : 0),
                  position: forward ? Position.Bottom : Position.Top,
              };
    const forward = sideways ? dx > 0 : dy > 0;
    const start = anchor(from, forward);
    const end = anchor(to, !forward);
    const [path] = getBezierPath({
        sourceX: start.x,
        sourceY: start.y,
        sourcePosition: start.position,
        targetX: end.x,
        targetY: end.y,
        targetPosition: end.position,
    });
    return <BaseEdge path={path} markerEnd={markerEnd} style={style} />;
}

/** One arrow per pair of services, however many variables link them. */
function dependencyEdges(dependencies: ProjectDependency[], services: ServiceCardItem[]): Edge[] {
    const names = new Map(services.map((service) => [service.id, service.name]));
    const envKeys = new Map<string, string[]>();
    const edges = new Map<string, Edge>();
    for (const { source_service_id: source, target_service_id: target, env_key } of dependencies) {
        if (!names.has(source) || !names.has(target)) continue;
        const id = `${source}-${target}`;
        const keys = [...(envKeys.get(id) ?? []), env_key];
        envKeys.set(id, keys);
        edges.set(id, {
            id,
            source: String(source),
            target: String(target),
            type: 'dependency',
            ariaLabel: `${names.get(source)} uses ${names.get(target)} through ${keys.join(', ')}`,
            markerEnd: { type: MarkerType.ArrowClosed, color: 'var(--muted-foreground)', width: 16, height: 16 },
            style: { stroke: 'var(--muted-foreground)', strokeWidth: 1.5, strokeDasharray: '5 4', opacity: 0.7 },
        });
    }
    return [...edges.values()];
}

const nodeTypes = { service: ProjectServiceNode };
const edgeTypes = { dependency: DependencyEdge };

interface ProjectCanvasProps extends ServiceActions {
    services: ServiceCardItem[];
    dependencies: ProjectDependency[];
    servers: ServiceCardServer[];
    containersFor: (service: ServiceCardItem) => LiveContainer[] | null;
}

function CanvasInner({
    services,
    dependencies,
    servers,
    containersFor,
    onOpenLogs,
    onOpenTerminal,
}: ProjectCanvasProps) {
    const ref = useRef<HTMLDivElement>(null);
    const [size, setSize] = useState({ width: 0, height: 0 });
    const { fitView } = useReactFlow();
    // Versioned: positions saved over an earlier default layout would overlap this one.
    const positionsKey = `openoxide.canvas.v2.project-${services[0]?.project_id}`;
    const [moved, setMoved] = useState(() => loadPositions(positionsKey));
    const [raised, setRaised] = useState<string>();
    const [arrangement, setArrangement] = useState(0);
    const [link, setLink] = useState<{ source: number; target: number }>();
    const linkSource = services.find((service) => service.id === link?.source);
    const linkTarget = services.find((service) => service.id === link?.target);

    const onNodesChange: OnNodesChange<ServiceNode> = (changes) => {
        const next = { ...moved };
        for (const change of changes) {
            if (change.type !== 'position' || !change.position) continue;
            next[change.id] = change.position;
            setRaised(change.id);
        }
        setMoved(next);
        if (!changes.some((change) => change.type === 'position' && change.dragging === false)) return;
        try {
            localStorage.setItem(positionsKey, JSON.stringify(next));
        } catch {
            // storage unavailable
        }
    };

    useEffect(() => {
        const observer = new ResizeObserver(([entry]) => setSize(entry.contentRect));
        observer.observe(ref.current!);
        return () => observer.disconnect();
    }, []);

    const autoArrange = () => {
        try {
            localStorage.removeItem(positionsKey);
        } catch {
            // storage unavailable
        }
        setMoved({});
        setRaised(undefined);
        setArrangement((count) => count + 1);
    };

    const edges = useMemo(() => dependencyEdges(dependencies, services), [dependencies, services]);
    const defaults = autoLayout(
        services.map((service) => String(service.id)),
        edges,
        size.width,
    );

    const nodes: ServiceNode[] = services.map((service) => ({
        id: String(service.id),
        type: 'service',
        position: moved[service.id] ?? defaults[service.id],
        width: NODE_WIDTH,
        height: NODE_HEIGHT,
        zIndex: raised === String(service.id) ? 1 : 0,
        measured: { width: NODE_WIDTH, height: NODE_HEIGHT },
        style: { pointerEvents: 'all' },
        data: {
            service,
            summary: summarizeService(service, servers, containersFor(service)),
            onOpenLogs,
            onOpenTerminal,
        },
    }));

    // Refit only when the arrangement changes, so live status updates keep the viewport the user chose.
    const layoutKey = JSON.stringify(defaults);
    useEffect(() => {
        const frame = requestAnimationFrame(() => void fitView(FIT));
        return () => cancelAnimationFrame(frame);
    }, [layoutKey, arrangement, size.width, size.height, fitView]);

    return (
        <div ref={ref} className="size-full">
            <ReactFlow
                nodes={size.width > 0 ? nodes : []}
                edges={size.width > 0 ? edges : []}
                edgeTypes={edgeTypes}
                edgesFocusable={false}
                nodeTypes={nodeTypes}
                onNodesChange={onNodesChange}
                isValidConnection={({ source, target }) => source !== target}
                onConnect={({ source, target }) => setLink({ source: Number(source), target: Number(target) })}
                nodesFocusable={false}
                elementsSelectable={false}
                minZoom={FIT.minZoom}
                maxZoom={2}
                proOptions={{ hideAttribution: true }}
                className={CANVAS_CLS}
                style={CANVAS_VARS}
            >
                <Background variant={BackgroundVariant.Lines} gap={40} lineWidth={0.6} />
                <Controls position="bottom-right" showInteractive={false} fitViewOptions={FIT}>
                    <ControlButton onClick={autoArrange} aria-label="Auto-arrange layout" title="Auto-arrange layout">
                        <LayoutGrid className="!fill-none" aria-hidden />
                    </ControlButton>
                </Controls>
            </ReactFlow>
            {linkSource && linkTarget && (
                <ServiceLinkDialog source={linkSource} target={linkTarget} onClose={() => setLink(undefined)} />
            )}
        </div>
    );
}

export function ProjectCanvas(props: ProjectCanvasProps) {
    return (
        <div className="relative h-[calc(100dvh_-_240px)] min-h-[420px] overflow-hidden rounded-[14px] border border-border bg-background">
            <ReactFlowProvider>
                <CanvasInner {...props} />
            </ReactFlowProvider>
        </div>
    );
}
