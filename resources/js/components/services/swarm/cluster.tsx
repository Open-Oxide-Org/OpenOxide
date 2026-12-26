import { Crown, Server } from 'lucide-react';
import { useEffect, useState } from 'react';
import { cn } from '../../../lib/utils';
import type { ClusterSnapshot, SwarmNode } from '../../servers/swarmTypes';
import { SlidingGroup } from '../../ListKit';
import { ServerOptionIcon } from '../../OsLogo';
import type { SearchSelectOption } from '../../ui/search-select';
import { loadSwarmTasks, swarmRequest } from './api';
import { Notice } from './fields';

export type DeployMode = 'standalone' | 'swarm';
export type SwarmTarget = 'pinned' | 'anywhere';

/** The server fields the Swarm controls read; all optional so a slimmer payload still renders. */
export interface ClusterServer {
    id: number;
    name: string;
    host?: string;
    status?: string;
    os_info?: string | null;
    swarm_role?: string | null;
    swarm_manager_server_id?: number | null;
    swarm_cluster_id?: string | null;
    swarm_node_id?: string | null;
}

const managerIdOf = (server: ClusterServer) =>
    server.swarm_role === 'manager' ? server.id : (server.swarm_manager_server_id ?? null);

const clusterKey = (server: ClusterServer) => String(server.swarm_cluster_id ?? managerIdOf(server));

export type ClusterNode = SwarmNode & { cluster: string };

/** Every node of the clusters these servers belong to, read from one manager per cluster. */
export function useClusterNodes(servers: ClusterServer[], enabled = true): ClusterNode[] {
    const [nodes, setNodes] = useState<ClusterNode[]>([]);
    const managers = new Map<string, number>();
    for (const server of servers) {
        const manager = server.swarm_role ? managerIdOf(server) : null;
        if (manager !== null) managers.set(clusterKey(server), manager);
    }
    const key = JSON.stringify([...managers]);

    useEffect(() => {
        if (!enabled) return;
        let current = true;
        void Promise.all(
            (JSON.parse(key) as [string, number][]).map(async ([cluster, id]) => {
                // The stored snapshot, answered at once; a stale one is synced in the background.
                const result = await swarmRequest<{ snapshot: ClusterSnapshot | null }>('GET', `/servers/${id}/swarm`);
                const nodes = result.ok ? (result.data.snapshot?.overview?.nodes ?? []) : [];
                return nodes.map((node) => ({ ...node, cluster }));
            }),
        ).then((lists) => {
            if (current) setNodes(lists.flat());
        });
        return () => {
            current = false;
        };
    }, [key, enabled]);

    return nodes;
}

export const nodeOf = (server: ClusterServer | undefined, nodes: SwarmNode[]) =>
    server?.swarm_node_id ? nodes.find((node) => node.id === server.swarm_node_id) : undefined;

/** The nodes of one server's cluster; none when it is in no Swarm. */
export const nodesBeside = (server: ClusterServer | undefined, nodes: ClusterNode[]) =>
    server?.swarm_role ? nodes.filter((node) => node.cluster === clusterKey(server)) : [];

export function roleOf(server: ClusterServer, nodes: SwarmNode[]): 'Leader' | 'Manager' | 'Worker' | null {
    if (!server.swarm_role) return null;
    if (nodeOf(server, nodes)?.leader) return 'Leader';
    return server.swarm_role === 'manager' ? 'Manager' : 'Worker';
}

export function RoleBadge({ role }: { role: string }) {
    return (
        <span className="inline-flex shrink-0 items-center gap-1 rounded-md border border-border bg-muted/50 px-1.5 text-[10px] leading-4 font-medium text-muted-foreground">
            {role === 'Leader' && <Crown className="size-2.5" />}
            {role}
        </span>
    );
}

export function serverSelectOption(server: ClusterServer, nodes: SwarmNode[], status = false): SearchSelectOption {
    const role = roleOf(server, nodes);
    return {
        value: String(server.id),
        label: server.name,
        detail: [role, server.host, status ? server.status : null].filter(Boolean).join(' · ') || undefined,
        detailIcon: role ? <RoleBadge role={role} /> : undefined,
        icon: <ServerOptionIcon server={server} />,
    };
}

/** What applies to a service that has no stored mode or target. */
export const defaultMode = (server: ClusterServer | undefined): DeployMode =>
    server && managerIdOf(server) !== null && server.swarm_role ? 'swarm' : 'standalone';

export const defaultTarget = (server: ClusterServer | undefined): SwarmTarget =>
    server?.swarm_role === 'worker' ? 'pinned' : 'anywhere';

function Segmented<T extends string>({
    label,
    value,
    options,
    onChange,
}: {
    label: string;
    value: T;
    options: { value: T; label: string; disabled?: boolean }[];
    onChange: (value: T) => void;
}) {
    return (
        <SlidingGroup
            role="radiogroup"
            aria-label={label}
            activeKey={value}
            pillClassName="bg-card shadow-[0_1px_1.5px_rgba(0,0,0,0.12)] dark:bg-foreground/10"
            className="grid grid-cols-2 gap-0.5 rounded-lg border border-border bg-muted/50 p-0.5"
        >
            {options.map((option) => (
                <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={value === option.value}
                    data-active={value === option.value}
                    disabled={option.disabled}
                    onClick={() => onChange(option.value)}
                    className={cn(
                        'relative z-10 h-7 cursor-pointer rounded-md px-2 text-xs font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-50',
                        value === option.value ? 'text-foreground' : 'text-muted-foreground hover:text-foreground',
                    )}
                >
                    {option.label}
                </button>
            ))}
        </SlidingGroup>
    );
}

/** Why the chosen placement could not run, or what it will not do. */
function warningsFor(
    server: ClusterServer,
    nodes: SwarmNode[],
    mode: DeployMode,
    target: SwarmTarget,
    { buildsImage, keepsData }: { buildsImage: boolean; keepsData: boolean },
) {
    const warnings: string[] = [];
    const node = nodeOf(server, nodes);
    if (!server.swarm_role) {
        if (mode === 'swarm') warnings.push(`${server.name} is not in a Swarm. Choose Standalone.`);
        return warnings;
    }
    if (managerIdOf(server) === null) {
        warnings.push(`The panel knows no manager for ${server.name}, so Swarm cannot deploy from it.`);
    }
    if (mode !== 'swarm') return warnings;
    if (server.status === 'offline') warnings.push(`${server.name} is offline.`);
    if (target === 'pinned' && node) {
        if (node.status !== 'ready') warnings.push(`${server.name} is down, so tasks cannot start on it.`);
        else if (node.availability !== 'active') {
            const state = node.availability === 'drain' ? 'drained' : 'paused';
            warnings.push(`${server.name} is ${state}. Set it to Active before deploying.`);
        }
    }
    if (target === 'anywhere' && buildsImage) {
        warnings.push('Without a registry the built image stays on one server, so tasks cannot spread to other nodes.');
    }
    if (target === 'anywhere' && keepsData) {
        warnings.push('Volume data stays on the node that first holds it; it does not follow tasks.');
    }
    return warnings;
}

/** Standalone or Swarm, then this server or any node, for a server that is part of a cluster. */
export function SwarmChoice({
    server,
    nodes,
    mode,
    target,
    onModeChange,
    onTargetChange,
    buildsImage,
    keepsData,
}: {
    server: ClusterServer;
    nodes: SwarmNode[];
    mode: DeployMode;
    target: SwarmTarget;
    onModeChange: (mode: DeployMode) => void;
    onTargetChange: (target: SwarmTarget) => void;
    /** Builds its own image and has no registry to share it through. */
    buildsImage: boolean;
    keepsData: boolean;
}) {
    const reachable = !!server.swarm_role && managerIdOf(server) !== null;
    const hint =
        mode === 'standalone'
            ? `One plain container on ${server.name}, outside the cluster.`
            : target === 'pinned'
              ? `Tasks run only on ${server.name}.`
              : 'The Swarm scheduler picks the node.';

    return (
        <div className="flex flex-col gap-2">
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                <Segmented
                    label="Deploy mode"
                    value={mode}
                    onChange={onModeChange}
                    options={[
                        { value: 'standalone', label: 'Standalone' },
                        { value: 'swarm', label: 'Swarm', disabled: !reachable },
                    ]}
                />
                {mode === 'swarm' && (
                    <Segmented
                        label="Placement"
                        value={target}
                        onChange={onTargetChange}
                        options={[
                            { value: 'pinned', label: 'This server' },
                            { value: 'anywhere', label: 'Any node' },
                        ]}
                    />
                )}
            </div>
            <p className="text-[11px] leading-snug text-muted-foreground">{hint}</p>
            {warningsFor(server, nodes, mode, target, { buildsImage, keepsData }).map((warning) => (
                <Notice key={warning}>{warning}</Notice>
            ))}
        </div>
    );
}

export interface RunningNode {
    name: string;
    replicas: number;
}

/** Where a Swarm service's tasks actually run; `null` until known or when the cluster cannot answer. */
export function useRunningNodes(
    serviceId: number,
    enabled: boolean,
    servers: { id: number; name: string }[],
    refreshKey?: string,
): RunningNode[] | null {
    const [tasks, setTasks] = useState<{ node: string; server_id: number | null }[] | null>(null);

    useEffect(() => {
        if (!enabled) return;
        let current = true;
        void loadSwarmTasks(serviceId).then((result) => {
            if (!current) return;
            setTasks(
                result.ok
                    ? result.data.filter(
                          (task) =>
                              task.desired_state.toLowerCase() === 'running' &&
                              task.current_state.toLowerCase().startsWith('running'),
                      )
                    : null,
            );
        });
        return () => {
            current = false;
        };
    }, [serviceId, enabled, refreshKey]);

    if (!enabled || !tasks) return null;
    const counts = new Map<string, number>();
    for (const task of tasks) {
        const name = servers.find((s) => s.id === task.server_id)?.name ?? task.node;
        counts.set(name, (counts.get(name) ?? 0) + 1);
    }
    return [...counts].map(([name, replicas]) => ({ name, replicas }));
}

export function RunningOn({ nodes }: { nodes: RunningNode[] }) {
    return (
        <p className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
            <Server className="size-3.5 shrink-0" />
            {nodes.length ? 'Running on' : 'No task is running on any node.'}
            {nodes.map((node) => (
                <span key={node.name} className="font-medium text-foreground">
                    {node.name}
                    {node.replicas > 1 && ` ×${node.replicas}`}
                </span>
            ))}
        </p>
    );
}
