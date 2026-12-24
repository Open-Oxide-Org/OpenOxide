import { Handle, type Node, type NodeProps, Position } from '@xyflow/react';
import { Check, Clock, Loader2, MoreHorizontal, Pencil, Trash2, X } from 'lucide-react';
import { createContext, useContext } from 'react';
import { cn } from '../../lib/utils';
import { GithubIcon } from '../icons/BrandLogos';
import { ProviderIcon } from '../notifications/providers';
import { DestinationIcon } from '../shared/DestinationIcon';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../ui/dropdown';
import { ServiceIcon } from '../shared/ServiceIcon';
import {
    NODE_META,
    type NodeVisual,
    type NodeCategory,
    type NodeConfig,
    PORT_LABEL,
    type Port,
    type StepStatus,
} from './types';

export type FlowData = {
    config: NodeConfig;
    summary: string;
    title?: string;
    name?: string;
    description?: string;
    visual?: NodeVisual;
    status?: StepStatus;
} & Record<string, unknown>;
export type FlowNode = Node<FlowData, 'workflow'>;

/** Categories stay neutral: colour is reserved for run status and the true/false/error ports. */
export const CATEGORY_TONE: Record<NodeCategory, { chip: string; swatch: string }> = {
    trigger: { chip: 'bg-muted text-foreground', swatch: '#737373' },
    infrastructure: { chip: 'bg-muted text-foreground', swatch: '#737373' },
    logic: { chip: 'bg-muted text-foreground', swatch: '#737373' },
    integration: { chip: 'bg-muted text-foreground', swatch: '#737373' },
};

export const PORT_COLOR: Record<Port, string> = {
    next: 'var(--muted-foreground)',
    true: '#10b981',
    false: '#f59e0b',
    error: '#f43f5e',
};

const STATUS_BADGE: Record<StepStatus, { label: string; cls: string; icon: React.ReactNode } | null> = {
    pending: null,
    skipped: {
        label: 'Skipped',
        cls: 'text-muted-foreground',
        icon: null,
    },
    running: {
        label: 'Running',
        cls: 'text-sky-600 dark:text-sky-400',
        icon: <Loader2 className="size-3 animate-spin" />,
    },
    waiting: {
        label: 'Waiting',
        cls: 'text-amber-600 dark:text-amber-400',
        icon: <Clock className="size-3" />,
    },
    succeeded: {
        label: 'Done',
        cls: 'text-emerald-600 dark:text-emerald-400',
        icon: <Check className="size-3" strokeWidth={3} />,
    },
    failed: {
        label: 'Failed',
        cls: 'text-rose-600 dark:text-rose-400',
        icon: <X className="size-3" strokeWidth={3} />,
    },
};

/** The card's frame while a run is on this node or has been: the canvas shows the run live. */
const STATUS_FRAME: Record<StepStatus, string> = {
    pending: '',
    running: 'border-sky-500/60',
    waiting: 'border-amber-500/60',
    succeeded: '',
    failed: 'border-rose-500/60',
    skipped: 'opacity-55',
};

/** Where each output sits along the card's bottom edge, so branches never overlap. */
const PORT_X: Record<Port, number> = {
    next: 0.5,
    true: 0.3,
    false: 0.7,
    error: 0.84,
};

/** What a card can do to itself; the canvas provides it so a card needs no callbacks in its data. */
export const NodeActionsContext = createContext<{
    open: (id: string) => void;
    remove: (id: string) => void;
}>({
    open: () => {},
    remove: () => {},
});

const HANDLE = '!size-2 !rounded-full !border-0 !ring-[3px] !ring-background transition-transform hover:!scale-150';

export function WorkflowNodeCard({ id, data, selected, dragging }: NodeProps<FlowNode>) {
    const { open, remove } = useContext(NodeActionsContext);
    const kind = data.config.kind;
    const meta = NODE_META[kind];
    const Icon = meta.icon;
    const logo = data.visual?.destination ? (
        <DestinationIcon provider={data.visual.destination} className="size-5" />
    ) : data.visual?.service ? (
        <ServiceIcon service={data.visual.service} className="size-5" />
    ) : data.visual?.channel ? (
        <ProviderIcon kind={data.visual.channel} className="size-5" />
    ) : data.visual?.git ? (
        <GithubIcon className="size-5" />
    ) : data.visual?.icon ? (
        <data.visual.icon className="size-5 shrink-0 text-foreground" strokeWidth={1.75} />
    ) : null;
    const badge = data.status ? STATUS_BADGE[data.status] : null;

    const indicator = badge && (
        <span
            title={badge.label}
            className={cn(
                'absolute flex size-3 items-center justify-center',
                'right-[8.5px] bottom-[9.5px]',
                badge.cls,
            )}
        >
            {badge.icon ?? <span className="size-1.5 rounded-full bg-current" />}
        </span>
    );
    const text = (
        <span className="flex min-w-0 flex-1 flex-col whitespace-nowrap">
            <span className="truncate text-[13.5px]/[18px] font-medium tracking-[-0.01em] text-foreground">
                {data.name?.trim() || (data.title ?? meta.label)}
            </span>
            <span className="truncate text-[12px]/4 text-muted-foreground">
                {data.description?.trim() || data.summary}
            </span>
        </span>
    );
    const handles = (
        <>
            {kind !== 'trigger' && (
                <Handle type="target" position={Position.Top} className={cn(HANDLE, '!bg-muted-foreground')} />
            )}
            {meta.ports.map((port) => (
                <Handle
                    key={port}
                    id={port}
                    type="source"
                    position={Position.Bottom}
                    title={PORT_LABEL[port]}
                    className={HANDLE}
                    style={{
                        background: PORT_COLOR[port],
                        left: `${PORT_X[port] * 100}%`,
                    }}
                />
            ))}
        </>
    );

    return (
        <div data-step-status={data.status} className="group relative h-[86px] w-[214px]">
            <div
                className={cn(
                    'flex size-full flex-col rounded-[18px] border bg-muted p-1 shadow-[0_4px_10px_-4px_rgb(0_0_0/0.12)] transition-[border-color,box-shadow,opacity] duration-150 dark:bg-background dark:shadow-[0_6px_14px_-6px_rgb(0_0_0/0.6)]',
                    selected ? 'border-foreground/50 ring-2 ring-ring/40' : 'border-border hover:border-foreground/25',
                    data.status && STATUS_FRAME[data.status],
                )}
            >
                <div className="relative flex min-h-0 flex-1 items-center gap-3 rounded-[13px] border border-border/70 bg-card px-3.5 dark:shadow-[inset_0_1px_0_rgb(255_255_255/0.04)]">
                    {logo ?? <Icon className="size-5 shrink-0 text-foreground" strokeWidth={1.75} />}
                    {text}
                    {indicator}
                    {!dragging && (
                        <div
                            className={cn(
                                'nodrag nopan absolute top-1.5 right-1.5 transition-opacity has-data-popup-open:opacity-100',
                                selected ? 'opacity-100' : 'opacity-0 group-hover:opacity-100',
                            )}
                        >
                            <DropdownMenu>
                                <DropdownMenuTrigger
                                    aria-label="Node actions"
                                    className="flex size-5 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40"
                                >
                                    <MoreHorizontal className="size-4" />
                                </DropdownMenuTrigger>
                                <DropdownMenuContent align="end" className="w-36 p-1">
                                    <DropdownMenuItem onClick={() => open(id)}>
                                        <Pencil /> Edit
                                    </DropdownMenuItem>
                                    {kind !== 'trigger' && (
                                        <DropdownMenuItem variant="destructive" onClick={() => remove(id)}>
                                            <Trash2 /> Delete
                                        </DropdownMenuItem>
                                    )}
                                </DropdownMenuContent>
                            </DropdownMenu>
                        </div>
                    )}
                </div>
            </div>
            {handles}
        </div>
    );
}
