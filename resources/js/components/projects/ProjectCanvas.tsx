import { Link } from '@inertiajs/react';
import {
    Background,
    BackgroundVariant,
    BaseEdge,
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
import { Globe } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { cn } from '../../lib/utils';
import { CANVAS_CLS, CANVAS_VARS, NODE_SHADOW } from '../shared/canvasTheme';
import type { LiveContainer } from '../shared/liveContainers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { TONE_DOT } from '../services/serviceStatus';
import { type ServiceCardData, type ServiceCardItem, type ServiceCardServer, useServiceMenu } from './ServiceCard';
import { type ServiceSummary, summarizeService } from './serviceSummary';

const NODE_WIDTH = 288;
const NODE_HEIGHT = 102;
const GAP = 48;
const FIT = { padding: 0.12, minZoom: 0.2, maxZoom: 1 };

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
            {/* React Flow only draws edges between handles; DependencyEdge picks the real sides. */}
            <Handle type="target" position={Position.Left} isConnectable={false} className="invisible" />
            <Handle type="source" position={Position.Right} isConnectable={false} className="invisible" />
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
                  x: x + (forward ? NODE_WIDTH : 0),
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
    const positionsKey = `openoxide.canvas.project-${services[0]?.project_id}`;
    const [moved, setMoved] = useState(() => loadPositions(positionsKey));
    const [raised, setRaised] = useState<string>();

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

    // As many columns as fit, but never a single long strip on a wide screen.
    const columns = Math.max(
        1,
        Math.min(Math.floor(size.width / (NODE_WIDTH + GAP)), Math.ceil(Math.sqrt(services.length * 1.6))),
    );

    const nodes: ServiceNode[] = services.map((service, index) => ({
        id: String(service.id),
        type: 'service',
        position: moved[service.id] ?? {
            x: (index % columns) * (NODE_WIDTH + GAP),
            y: Math.floor(index / columns) * (NODE_HEIGHT + GAP),
        },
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

    const edges = useMemo(() => dependencyEdges(dependencies, services), [dependencies, services]);

    // Refit only when the arrangement changes, so live status updates keep the viewport the user chose.
    const layoutKey = useMemo(() => `${columns}:${services.map((s) => s.id).join()}`, [columns, services]);
    useEffect(() => {
        const frame = requestAnimationFrame(() => void fitView(FIT));
        return () => cancelAnimationFrame(frame);
    }, [layoutKey, size.width, size.height, fitView]);

    return (
        <div ref={ref} className="size-full">
            <ReactFlow
                nodes={size.width > 0 ? nodes : []}
                edges={size.width > 0 ? edges : []}
                edgeTypes={edgeTypes}
                edgesFocusable={false}
                nodeTypes={nodeTypes}
                onNodesChange={onNodesChange}
                nodesConnectable={false}
                nodesFocusable={false}
                elementsSelectable={false}
                minZoom={FIT.minZoom}
                maxZoom={2}
                proOptions={{ hideAttribution: true }}
                className={CANVAS_CLS}
                style={CANVAS_VARS}
            >
                <Background variant={BackgroundVariant.Lines} gap={40} lineWidth={0.6} />
                <Controls position="bottom-right" showInteractive={false} fitViewOptions={FIT} />
            </ReactFlow>
        </div>
    );
}

export function ProjectCanvas(props: ProjectCanvasProps) {
    return (
        <div className="h-[calc(100dvh_-_240px)] min-h-[420px] overflow-hidden rounded-[14px] border border-border bg-background">
            <ReactFlowProvider>
                <CanvasInner {...props} />
            </ReactFlowProvider>
        </div>
    );
}
