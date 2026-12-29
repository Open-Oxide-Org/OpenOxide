import { useHttp } from '@inertiajs/react';
import { useEcho } from '@laravel/echo-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { echoEnabled } from '../../lib/reverb';
import { loadSwarmTasks } from '../services/swarm/api';
import type { ServiceStats } from './serviceStats';
import { SwarmTaskFeed } from './swarmTaskFeed';

export interface LiveContainer {
    service_id: number;
    name: string;
    service: string | null;
    state: string;
    started_at: string | null;
    cpu_percent: number | null;
    mem_used: number | null;
    /** `0` when unlimited. */
    mem_limit: number;
    /** Only for a running container with a health check. */
    health?: 'starting' | 'healthy' | 'unhealthy' | null;
    /** Only reported by a host link. */
    restart_count?: number | null;
}

interface Sample {
    sequence: number;
    part: number;
    parts: number;
    containers: LiveContainer[];
}

/** One Swarm task, with the panel server its node is registered as. */
export interface LiveTask {
    desired_state: string;
    current_state: string;
    server_id: number | null;
}

/** Its containers are Swarm tasks, which may run on any node of the cluster. */
export function runsOnCluster(service: {
    kind: string;
    deploy_mode?: string | null;
    compose_type?: string | null;
}): boolean {
    if (service.kind === 'compose') return service.compose_type?.toLowerCase() === 'stack';
    return service.deploy_mode === 'swarm';
}

type OnContainers = (serverId: number, containers: LiveContainer[] | null) => void;

const POLL_MS = 5_000;
/** Reading tasks asks a manager, so it is slower than reading containers. */
const TASK_POLL_MS = 10_000;
/** Broadcasts older than this mean the push channel is down, so the page polls instead. */
const PUSH_STALE_MS = 12_000;

function Push({ serverId, onSample }: { serverId: number; onSample: (containers: LiveContainer[]) => void }) {
    const pending = useRef<{ sequence: number; containers: LiveContainer[] }>({ sequence: -1, containers: [] });
    useEcho<Sample>(`servers.${serverId}`, '.containers.sampled', (sample) => {
        if (sample.part === 0) pending.current = { sequence: sample.sequence, containers: [] };
        if (pending.current.sequence !== sample.sequence) return;
        pending.current.containers.push(...sample.containers);
        if (sample.part === sample.parts - 1) onSample(pending.current.containers);
    });
    return null;
}

function ServerFeed({ serverId, onContainers }: { serverId: number; onContainers: OnContainers }) {
    const http = useHttp<Record<string, never>, { containers: LiveContainer[] }>({});
    const pushedAt = useRef(0);
    const polling = useRef(false);

    useEffect(() => {
        const load = () => {
            if (polling.current || Date.now() - pushedAt.current < PUSH_STALE_MS) return;
            polling.current = true;
            // A push that arrived while the request was in flight is newer than its answer.
            const settle = (containers: LiveContainer[] | null) => {
                if (Date.now() - pushedAt.current >= PUSH_STALE_MS) onContainers(serverId, containers);
            };
            void http
                .get(`/servers/${serverId}/containers`, {
                    onSuccess: (response) => settle(response.containers),
                    onHttpException: () => settle(null),
                    onNetworkError: () => settle(null),
                })
                .catch(() => settle(null))
                .finally(() => {
                    polling.current = false;
                });
        };
        load();
        const timer = setInterval(load, POLL_MS);
        return () => clearInterval(timer);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [serverId]);

    const onSample = useCallback(
        (containers: LiveContainer[]) => {
            pushedAt.current = Date.now();
            onContainers(serverId, containers);
        },
        [serverId, onContainers],
    );

    return echoEnabled ? <Push serverId={serverId} onSample={onSample} /> : null;
}

function TaskFeed({
    serviceId,
    serverIds,
    onTasks,
}: {
    serviceId: number;
    serverIds: (number | null)[];
    onTasks: (serviceId: number, tasks: LiveTask[] | null) => void;
}) {
    const reading = useRef(false);
    const read = async () => {
        if (reading.current) return;
        reading.current = true;
        const result = await loadSwarmTasks(serviceId).catch(() => null);
        reading.current = false;
        onTasks(serviceId, result?.ok ? result.data : null);
    };
    return <SwarmTaskFeed serviceId={serviceId} serverIds={serverIds} pollMs={TASK_POLL_MS} read={() => void read()} />;
}

const wantedTasks = (tasks: LiveTask[]) => tasks.filter((task) => task.desired_state.toLowerCase() === 'running');
const taskRuns = (task: LiveTask) => task.current_state.toLowerCase().startsWith('running');

type LiveService = { id: number; server_id: number | null };

/**
 * Live containers of the given servers, pushed over Echo with polling as the fallback.
 * Render `feeds`; `containersFor` answers `null` while a server has not reported or cannot be reached.
 *
 * Services listed in `clusterServiceIds` are followed to whichever nodes their tasks run on.
 */
export function useLiveContainers(serverIds: (number | null)[], clusterServiceIds: number[] = []) {
    const [servers, setServers] = useState<Record<number, LiveContainer[] | null>>({});
    const [tasks, setTasks] = useState<Record<number, LiveTask[] | null>>({});

    const onContainers = useCallback<OnContainers>((serverId, containers) => {
        setServers((previous) => ({ ...previous, [serverId]: containers }));
    }, []);
    const onTasks = useCallback((serviceId: number, listed: LiveTask[] | null) => {
        setTasks((previous) => ({ ...previous, [serviceId]: listed }));
    }, []);

    const clusterIds = new Set(clusterServiceIds);
    const taskServers = [...clusterIds].flatMap((id) => wantedTasks(tasks[id] ?? []).map((task) => task.server_id));
    const feeds = [
        ...[...new Set([...serverIds, ...taskServers].filter((id) => id !== null))].map((id) => (
            <ServerFeed key={`server-${id}`} serverId={id} onContainers={onContainers} />
        )),
        ...[...clusterIds].map((id) => (
            <TaskFeed
                key={`service-${id}`}
                serviceId={id}
                serverIds={[...serverIds, ...taskServers]}
                onTasks={onTasks}
            />
        )),
    ];

    /** `null` for a standalone service, and while the cluster has not said where the tasks are. */
    const tasksFor = (serviceId: number): LiveTask[] | null =>
        clusterIds.has(serviceId) ? (tasks[serviceId] ?? null) : null;

    /** The servers whose containers make up the service. */
    const serversFor = (service: LiveService): number[] => {
        const listed = tasksFor(service.id);
        const nodes = listed ? wantedTasks(listed).flatMap((task) => task.server_id ?? []) : [];
        if (nodes.length > 0) return [...new Set(nodes)];
        return service.server_id === null ? [] : [service.server_id];
    };

    const onServer = (serverId: number, serviceId: number) =>
        servers[serverId]?.filter((c) => c.service_id === serviceId) ?? null;

    const containersFor = (service: LiveService): LiveContainer[] | null => {
        if (!clusterIds.has(service.id)) {
            return service.server_id === null ? null : onServer(service.server_id, service.id);
        }
        const listed = tasksFor(service.id);
        const lists = serversFor(service).map((id) => onServer(id, service.id));
        const found = lists.flatMap((list) => list ?? []);
        if (found.length > 0) return found;
        // Finding nothing only means something when every node with a task has answered.
        const complete =
            listed !== null &&
            wantedTasks(listed).every((task) => task.server_id !== null) &&
            lists.every((list) => list !== null);
        return complete ? found : null;
    };

    /** Usage across every node; `null` rather than a total that leaves a running task out. */
    const usageFor = (service: LiveService): ServiceStats | null => {
        const containers = containersFor(service);
        if (!containers) return null;
        const listed = tasksFor(service.id);
        const missing = listed
            ?.filter((task) => task.desired_state.toLowerCase() === 'running' && taskRuns(task))
            .some((task) => task.server_id === null || !servers[task.server_id]);
        return missing ? null : sumUsage(containers);
    };

    const serverContainers = (serverId: number | null | undefined): LiveContainer[] | null =>
        serverId == null ? null : (servers[serverId] ?? null);

    return { containersFor, serverContainers, serversFor, tasksFor, usageFor, feeds };
}

/** Combined usage of the running containers; the limit is only known when every one of them is capped. */
export function sumUsage(containers: LiveContainer[]): ServiceStats | null {
    const measured = containers.filter((c) => c.cpu_percent !== null && c.mem_used !== null);
    if (measured.length === 0) return null;
    return {
        cpu_percent: measured.reduce((sum, c) => sum + (c.cpu_percent ?? 0), 0),
        mem_used: measured.reduce((sum, c) => sum + (c.mem_used ?? 0), 0),
        mem_limit: measured.every((c) => c.mem_limit > 0) ? measured.reduce((sum, c) => sum + c.mem_limit, 0) : 0,
    };
}

/**
 * The status to show for a service: what Docker reports now, unless the panel is itself in the middle
 * of an operation. A Swarm service is judged by its tasks, which cover every node.
 */
export function liveStatus(
    status: string,
    containers: LiveContainer[] | null,
    deploying = false,
    tasks: LiveTask[] | null = null,
): string {
    const recorded = status.toLowerCase();
    if (deploying || /stopping|cancelling|deploying|building|starting/.test(recorded)) return status;
    if (tasks) {
        const wanted = wantedTasks(tasks);
        if (wanted.length === 0) return /running|active|healthy/.test(recorded) ? 'stopped' : status;
        return wanted.some(taskRuns) ? 'running' : 'restarting';
    }
    if (!containers) return status;
    if (containers.length === 0) return /running|active|healthy/.test(recorded) ? 'stopped' : status;
    const running = containers.filter((c) => c.state === 'running').length;
    if (running === containers.length) return 'running';
    if (containers.some((c) => c.state === 'restarting')) return 'restarting';
    // One-off compose containers exit successfully and leave the stack partly running.
    return running > 0 ? 'running' : 'stopped';
}

export const SERVER_OFFLINE_HINT = 'Server offline';

/**
 * Whether a recorded "running" can no longer be trusted: the server is offline and no container still
 * reports in. It is unknown rather than stopped, since Swarm tasks may run on other nodes. With the
 * tasks read from a manager it is known either way.
 */
export function isStatusUnknown(
    status: string,
    serverStatus: string | null | undefined,
    containers: LiveContainer[] | null,
    tasks: LiveTask[] | null = null,
): boolean {
    return (
        !tasks &&
        serverStatus === 'offline' &&
        /running|active|healthy/.test(status.toLowerCase()) &&
        !containers?.some((c) => c.state === 'running')
    );
}
