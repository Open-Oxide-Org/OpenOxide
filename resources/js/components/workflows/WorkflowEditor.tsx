import {
    Background,
    BackgroundVariant,
    BaseEdge,
    Controls,
    type Connection,
    type Edge,
    type EdgeProps,
    EdgeLabelRenderer,
    getBezierPath,
    useReactFlow,
    Panel,
    ReactFlow,
    ReactFlowProvider,
    useEdgesState,
    useNodesState,
} from '@xyflow/react';
import '@xyflow/react/dist/style.css';
import { Maximize2, Minimize2, Plus, Search, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { NodeConfigSheet } from './NodeConfigSheet';
import { type FlowNode, NodeActionsContext, PORT_COLOR, WorkflowNodeCard } from './WorkflowNodeCard';
import {
    ADDABLE_KINDS,
    CATEGORY_LABEL,
    defaultConfig,
    NODE_CATEGORY,
    NODE_META,
    type NodeCategory,
    type NodeConfig,
    type NodeKind,
    PORT_LABEL,
    type PickerOption,
    type Port,
    type StepStatus,
    summarize,
    visualOf,
    TRIGGER_META,
    type WorkflowGraph,
    type WorkflowRun,
    type WorkflowTrigger,
} from './types';
import { useRevealNewNode } from './useRevealNewNode';

const nodeTypes = { workflow: WorkflowNodeCard };

/** A wire that shows a delete button at its midpoint while selected (Backspace/Delete works too). */
function WorkflowEdge({ id, selected, style, markerEnd, interactionWidth, ...path }: EdgeProps) {
    const { deleteElements } = useReactFlow();
    const [d, x, y] = getBezierPath(path);
    return (
        <>
            <BaseEdge id={id} path={d} style={style} markerEnd={markerEnd} interactionWidth={interactionWidth} />
            {selected && (
                <EdgeLabelRenderer>
                    <button
                        type="button"
                        aria-label="Delete connection"
                        title="Delete connection"
                        onClick={() => void deleteElements({ edges: [{ id }] })}
                        className="nodrag nopan pointer-events-auto absolute flex size-6 items-center justify-center rounded-full border border-border bg-card text-muted-foreground shadow-md hover:border-rose-500 hover:bg-rose-500 hover:text-white"
                        style={{
                            transform: `translate(-50%, -50%) translate(${x}px, ${y}px)`,
                        }}
                    >
                        <Trash2 className="size-3" />
                    </button>
                </EdgeLabelRenderer>
            )}
        </>
    );
}

const edgeTypes = { workflow: WorkflowEdge };

// Branch ports (true/false/error) are conditional, so they are dashed; only `next` always runs.
function toEdge(source: string, target: string, port: Port): Edge {
    return {
        id: `${source}:${port}:${target}`,
        source,
        target,
        sourceHandle: port,
        type: 'workflow',
        interactionWidth: 28,
        style: {
            stroke: PORT_COLOR[port],
            strokeWidth: 1.4,
            strokeDasharray: port === 'next' ? undefined : '5 4',
        },
    };
}

function nodeData(config: NodeConfig, lookups: Parameters<typeof toFlowNode>[2]) {
    return {
        config,
        summary: summarize(config, lookups),
        visual: visualOf(config, lookups),
    };
}

function toFlowNode(
    node: WorkflowGraph['nodes'][number],
    index: number,
    lookups: {
        servers: PickerOption[];
        services: PickerOption[];
        workflows: PickerOption[];
        channels: PickerOption[];
        certificates: PickerOption[];
        dnsZones: PickerOption[];
    },
): FlowNode {
    return {
        id: node.id,
        type: 'workflow',
        position: node.position ?? { x: 0, y: index * 220 },
        deletable: node.config.kind !== 'trigger',
        data: {
            ...nodeData(node.config, lookups),
            name: node.name,
            description: node.description,
        },
    };
}

export function serializeGraph(nodes: FlowNode[], edges: Edge[]): WorkflowGraph {
    return {
        nodes: nodes.map((node) => ({
            id: node.id,
            config: node.data.config,
            ...(node.data.name?.trim() && { name: node.data.name.trim() }),
            ...(node.data.description?.trim() && {
                description: node.data.description.trim(),
            }),
            position: {
                x: Math.round(node.position.x),
                y: Math.round(node.position.y),
            },
        })),
        edges: edges.map((edge) => ({
            source: edge.source,
            target: edge.target,
            port: (edge.sourceHandle ?? 'next') as Port,
        })),
    };
}

function reaches(edges: Edge[], from: string, to: string): boolean {
    const seen = new Set<string>();
    const stack = [from];
    while (stack.length) {
        const id = stack.pop()!;
        if (id === to) return true;
        if (seen.has(id)) continue;
        seen.add(id);
        edges.filter((edge) => edge.source === id).forEach((edge) => stack.push(edge.target));
    }
    return false;
}

const PALETTE: NodeCategory[] = ['infrastructure', 'logic', 'integration'];

function AddNodeMenu({
    onAdd,
    onOpenChange,
}: {
    onAdd: (kind: NodeKind) => void;
    onOpenChange: (open: boolean) => void;
}) {
    const [open, setOpen] = useState(false);
    const [query, setQuery] = useState('');
    const [active, setActive] = useState(0);
    const needle = query.trim().toLowerCase();
    const groups = PALETTE.map((category) => ({
        category,
        kinds: ADDABLE_KINDS.filter(
            (kind) =>
                NODE_CATEGORY[kind] === category &&
                (!needle || `${NODE_META[kind].label} ${NODE_META[kind].hint}`.toLowerCase().includes(needle)),
        ),
    })).filter((group) => group.kinds.length > 0);
    const flat = groups.flatMap((group) => group.kinds);

    const pick = (kind: NodeKind) => {
        setOpen(false);
        onOpenChange(false);
        setQuery('');
        setActive(0);
        onAdd(kind);
    };

    const onKeyDown = (event: React.KeyboardEvent) => {
        if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            const step = event.key === 'ArrowDown' ? 1 : -1;
            setActive((current) => (current + step + flat.length) % Math.max(flat.length, 1));
        } else if (event.key === 'Enter' && flat[active]) {
            pick(flat[active]);
        }
    };

    return (
        <Popover
            open={open}
            onOpenChange={(next) => {
                setOpen(next);
                onOpenChange(next);
                if (!next) {
                    setQuery('');
                    setActive(0);
                }
            }}
        >
            <PopoverTrigger
                render={
                    <Button type="button" size="sm">
                        <Plus /> Add step
                    </Button>
                }
            />
            <PopoverContent align="end" className="w-80 p-0">
                <div className="flex items-center gap-2.5 border-b border-border px-3.5">
                    <Search className="size-4 shrink-0 text-muted-foreground" />
                    <input
                        autoFocus
                        value={query}
                        onChange={(event) => {
                            setQuery(event.target.value);
                            setActive(0);
                        }}
                        onKeyDown={onKeyDown}
                        placeholder="Search steps…"
                        className="h-11 w-full bg-transparent text-[13px] outline-none placeholder:text-muted-foreground"
                    />
                </div>
                <div className="max-h-[22rem] overflow-y-auto py-1.5">
                    {flat.length === 0 && (
                        <p className="px-3 py-8 text-center text-[12px] text-muted-foreground">No matching steps</p>
                    )}
                    {groups.map(({ category, kinds }) => (
                        <div key={category} className="px-1.5 pb-1">
                            <p className="px-2.5 pt-2.5 pb-1 text-[11px] font-medium text-muted-foreground">
                                {CATEGORY_LABEL[category]}
                            </p>
                            {kinds.map((kind) => {
                                const { icon: Icon, label, hint } = NODE_META[kind];
                                return (
                                    <button
                                        key={kind}
                                        type="button"
                                        onClick={() => pick(kind)}
                                        onMouseEnter={() => setActive(flat.indexOf(kind))}
                                        className={cn(
                                            'flex w-full cursor-pointer items-center gap-3 rounded-lg px-2.5 py-2 text-left outline-none',
                                            flat[active] === kind && 'bg-accent/70',
                                        )}
                                    >
                                        <Icon
                                            className="size-[18px] shrink-0 text-muted-foreground"
                                            strokeWidth={1.75}
                                        />
                                        <span className="min-w-0">
                                            <span className="block text-[13px] leading-[18px] font-medium">
                                                {label}
                                            </span>
                                            <span className="block text-[11.5px] leading-4 text-muted-foreground">
                                                {hint}
                                            </span>
                                        </span>
                                    </button>
                                );
                            })}
                        </div>
                    ))}
                </div>
            </PopoverContent>
        </Popover>
    );
}

function PortLegend() {
    const entries: Port[] = ['next', 'true', 'false', 'error'];
    return (
        <div className="flex items-center gap-3 rounded-lg border border-border bg-card/90 px-3 py-1.5 text-[11px] text-muted-foreground shadow-md backdrop-blur">
            {entries.map((port) => (
                <span key={port} className="flex items-center gap-1.5">
                    <span className="size-2 rounded-full" style={{ background: PORT_COLOR[port] }} />
                    {PORT_LABEL[port]}
                </span>
            ))}
        </div>
    );
}

function EditorInner({
    graph,
    servers,
    services,
    channels,
    projects,
    workflows,
    certificates,
    dnsZones,
    statuses,
    lastRun,
    trigger,
    webhookUrl,
    onChange,
    onTriggerChange,
    expanded,
    onToggleExpanded,
    addStepSlot,
}: {
    /** Where "Add step" sits outside the canvas. */
    addStepSlot: HTMLElement | null;
    expanded: boolean;
    onToggleExpanded: () => void;
    graph: WorkflowGraph;
    servers: PickerOption[];
    services: PickerOption[];
    channels: PickerOption[];
    projects: PickerOption[];
    workflows: PickerOption[];
    certificates: PickerOption[];
    dnsZones: PickerOption[];
    statuses: Record<string, StepStatus>;
    lastRun?: WorkflowRun;
    trigger: WorkflowTrigger;
    webhookUrl: string | null;
    onChange: (graph: WorkflowGraph) => void;
    onTriggerChange: (trigger: WorkflowTrigger) => void;
}) {
    const lookups = useMemo(
        () => ({ servers, services, workflows, channels, certificates, dnsZones }),
        [servers, services, workflows, channels, certificates, dnsZones],
    );
    const [nodes, setNodes, onNodesChange] = useNodesState<FlowNode>(
        graph.nodes.map((node, index) => toFlowNode(node, index, lookups)),
    );
    const [edges, setEdges, onEdgesChange] = useEdgesState<Edge>(
        graph.edges.map((edge) => toEdge(edge.source, edge.target, edge.port)),
    );
    const [openId, setOpenId] = useState<string | null>(null);
    const counter = useRef(graph.nodes.length);
    const { fitView } = useReactFlow();
    const menuOpen = useRef(false);
    const openIdRef = useRef<string | null>(null);
    openIdRef.current = openId;
    const { reveal, highlightedId } = useRevealNewNode(nodes, openId);

    // Re-fit once the container has resized so nodes and edges fill the new canvas.
    const firstExpand = useRef(true);
    useEffect(() => {
        if (firstExpand.current) {
            firstExpand.current = false;
            return;
        }
        const timer = window.setTimeout(() => void fitView({ padding: 0.25, maxZoom: 1, duration: 200 }), 60);
        return () => window.clearTimeout(timer);
    }, [expanded, fitView]);

    // Escape leaves expanded mode, unless it is meant for the step menu or the config sheet.
    useEffect(() => {
        if (!expanded) return;
        const onKey = (event: KeyboardEvent) => {
            if (event.key !== 'Escape' || event.defaultPrevented || menuOpen.current || openIdRef.current) return;
            onToggleExpanded();
        };
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
    }, [expanded, onToggleExpanded]);

    // Report edits upward; the first render reports nothing so the editor starts clean.
    const first = useRef(true);
    useEffect(() => {
        if (first.current) {
            first.current = false;
            return;
        }
        onChange(serializeGraph(nodes, edges));
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [
        nodes.map((n) => `${n.id}@${Math.round(n.position.x)},${Math.round(n.position.y)}`).join(),
        edges.length,
        JSON.stringify(nodes.map((n) => [n.data.config, n.data.name, n.data.description])),
        edges.map((e) => e.id).join(),
    ]);

    const shown = useMemo(
        () =>
            nodes.map((node) => ({
                ...node,
                className: node.id === highlightedId ? 'workflow-node-new' : undefined,
                data: {
                    ...node.data,
                    title: node.data.config.kind === 'trigger' ? TRIGGER_META[trigger.kind].label : undefined,
                    visual:
                        node.data.config.kind === 'trigger' && trigger.kind === 'git_push'
                            ? { git: true }
                            : node.data.visual,
                    summary:
                        node.data.config.kind === 'trigger' ? TRIGGER_META[trigger.kind].detail : node.data.summary,
                    status: statuses[node.id],
                },
            })),
        [nodes, statuses, trigger.kind, highlightedId],
    );

    // An edge into the node a run is on flows, so the path the run takes is visible.
    const shownEdges = useMemo(
        () =>
            edges.map((edge) => ({
                ...edge,
                animated: statuses[edge.target] === 'running' || statuses[edge.target] === 'waiting',
            })),
        [edges, statuses],
    );

    const isValidConnection = useCallback(
        (connection: Connection | Edge) =>
            connection.source !== connection.target &&
            !edges.some(
                (edge) =>
                    edge.source === connection.source &&
                    edge.target === connection.target &&
                    (edge.sourceHandle ?? 'next') === (connection.sourceHandle ?? 'next'),
            ) &&
            !reaches(edges, connection.target, connection.source),
        [edges],
    );

    const onConnect = useCallback(
        (connection: Connection) => {
            const port = (connection.sourceHandle ?? 'next') as Port;
            setEdges((current) => [...current, toEdge(connection.source, connection.target, port)]);
        },
        [setEdges],
    );

    const addNode = (kind: NodeKind, config: NodeConfig = defaultConfig(kind)) => {
        // A new condition starts by looking at the step added last, which is what it is usually placed after.
        const previous = [...nodes].reverse().find((node) => node.data.config.kind !== 'trigger');
        if (config.kind === 'condition' && !config.left && previous)
            config = { ...config, left: `{{steps.${previous.id}.output}}`, operator: 'non_empty' };
        counter.current += 1;
        let id = `${kind}_${counter.current}`;
        while (nodes.some((node) => node.id === id)) id = `${kind}_${++counter.current}`;
        const lowest = nodes.reduce((max, node) => Math.max(max, node.position.y), -220);
        const node = toFlowNode(
            {
                id,
                config,
                position: { x: nodes[0]?.position.x ?? 0, y: lowest + 220 },
            },
            0,
            lookups,
        );
        // Only the new step stays selected, so Delete cannot take an earlier selection with it.
        setNodes((current) => [
            ...current.map((other) => ({ ...other, selected: false })),
            { ...node, selected: true },
        ]);
        setEdges((current) => current.map((edge) => ({ ...edge, selected: false })));
        setOpenId(id);
        reveal(id);
    };

    const updateConfig = (config: NodeConfig) =>
        setNodes((current) =>
            current.map((node) =>
                node.id === openId ? { ...node, data: { ...node.data, ...nodeData(config, lookups) } } : node,
            ),
        );

    const updateMeta = (patch: { name?: string; description?: string }) =>
        setNodes((current) =>
            current.map((node) => (node.id === openId ? { ...node, data: { ...node.data, ...patch } } : node)),
        );

    const removeNode = (id: string) => {
        setNodes((current) => current.filter((node) => node.id !== id));
        setEdges((current) => current.filter((edge) => edge.source !== id && edge.target !== id));
        setOpenId((current) => (current === id ? null : current));
    };
    const removeSelected = () => openId && removeNode(openId);
    const nodeActions = useMemo(() => ({ open: setOpenId, remove: removeNode }), []);

    const selected = nodes.find((node) => node.id === openId);
    const addMenu = (
        <AddNodeMenu
            onAdd={addNode}
            onOpenChange={(open) => {
                menuOpen.current = open;
            }}
        />
    );

    return (
        <NodeActionsContext.Provider value={nodeActions}>
            <ReactFlow
                nodes={shown}
                edges={shownEdges}
                nodeTypes={nodeTypes}
                edgeTypes={edgeTypes}
                deleteKeyCode={['Backspace', 'Delete']}
                onNodesChange={onNodesChange}
                onEdgesChange={onEdgesChange}
                onConnect={onConnect}
                isValidConnection={isValidConnection}
                onNodeDoubleClick={(_, node) => setOpenId(node.id)}
                onPaneClick={() => setOpenId(null)}
                fitView
                fitViewOptions={{ padding: 0.25, maxZoom: 1 }}
                minZoom={0.2}
                maxZoom={1.5}
                proOptions={{ hideAttribution: true }}
                className="bg-[color-mix(in_srgb,var(--foreground)_3%,var(--background))] [&_.react-flow__node]:cursor-pointer [&_.react-flow__controls]:overflow-hidden [&_.react-flow__controls]:rounded-lg [&_.react-flow__controls]:border [&_.react-flow__controls]:border-border [&_.react-flow__controls]:shadow-md [&_.react-flow__edge.selected_path]:!stroke-[2.75px] [&_.react-flow__connection-path]:!stroke-primary [&_.react-flow__handle.connectingto]:!scale-150"
                style={
                    {
                        '--xy-controls-button-background-color': 'var(--card)',
                        '--xy-controls-button-background-color-hover': 'var(--accent)',
                        '--xy-controls-button-color': 'var(--muted-foreground)',
                        '--xy-controls-button-color-hover': 'var(--foreground)',
                        '--xy-controls-button-border-color': 'var(--border)',
                        '--xy-edge-stroke-default': 'var(--muted-foreground)',
                    } as React.CSSProperties
                }
            >
                <Background variant={BackgroundVariant.Dots} gap={22} size={1.4} color="var(--border)" />
                <Controls showInteractive={false} position="bottom-left" />
                <Panel position="top-left" className="max-md:!hidden">
                    <PortLegend />
                </Panel>
                <Panel position="top-right" className="flex items-center gap-2">
                    <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="bg-card shadow-md"
                        aria-label={expanded ? 'Restore canvas' : 'Expand canvas'}
                        title={expanded ? 'Restore canvas (Esc)' : 'Expand canvas'}
                        onClick={onToggleExpanded}
                    >
                        {expanded ? <Minimize2 /> : <Maximize2 />}
                        <span className="max-sm:hidden">{expanded ? 'Restore' : 'Expand'}</span>
                    </Button>
                    {/* The expanded canvas covers the page, so the button comes inside with it. */}
                    {expanded && addMenu}
                </Panel>
            </ReactFlow>
            {!expanded && addStepSlot && createPortal(addMenu, addStepSlot)}
            <NodeConfigSheet
                nodeId={openId}
                name={selected?.data.name ?? ''}
                description={selected?.data.description ?? ''}
                stepIds={nodes.filter((node) => node.id !== openId).map((node) => node.id)}
                steps={nodes
                    .filter((node) => node.id !== openId && node.data.config.kind !== 'trigger')
                    .map((node) => ({
                        id: node.id,
                        label: node.data.name || NODE_META[node.data.config.kind].label,
                    }))}
                lastRun={lastRun}
                onMetaChange={updateMeta}
                config={selected?.data.config ?? null}
                servers={servers}
                services={services}
                channels={channels}
                projects={projects}
                workflows={workflows}
                certificates={certificates}
                dnsZones={dnsZones}
                trigger={trigger}
                webhookUrl={webhookUrl}
                onChange={updateConfig}
                onTriggerChange={onTriggerChange}
                onDelete={removeSelected}
                onClose={() => setOpenId(null)}
            />
        </NodeActionsContext.Provider>
    );
}

/** The visual DAG canvas. It owns the graph while editing and reports every change through `onChange`. */
export function WorkflowEditor(props: Omit<React.ComponentProps<typeof EditorInner>, 'expanded' | 'onToggleExpanded'>) {
    const [expanded, setExpanded] = useState(false);
    const toggle = useCallback(() => setExpanded((current) => !current), []);
    return (
        <div
            className={cn('w-full bg-background', expanded ? 'fixed inset-0 z-40 h-dvh' : 'h-full min-h-[520px]')}
            data-testid="workflow-canvas"
        >
            <ReactFlowProvider>
                <EditorInner {...props} expanded={expanded} onToggleExpanded={toggle} />
            </ReactFlowProvider>
        </div>
    );
}
