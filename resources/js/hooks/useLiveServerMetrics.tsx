import { router } from '@inertiajs/react';
import { useEcho } from '@laravel/echo-react';
import { useCallback, useEffect, useState, useContext } from 'react';
import { echoEnabled } from '../lib/reverb';
import type { AgentMetrics } from '../types/agent';
import { DashboardRealtimeConnected } from './useDashboardRealtime';

/** Without a connection nothing is pushed, so the page asks for fresh figures instead. */
const RELOAD_MS = 5_000;

type OnMetrics = (serverId: number, metrics: AgentMetrics) => void;

function Feed({
    serverId,
    onMetrics,
    onAgentStatus,
}: {
    serverId: number;
    onMetrics: OnMetrics;
    onAgentStatus: (serverId: number) => void;
}) {
    useEcho(`servers.${serverId}`, '.agent.status', () => onAgentStatus(serverId));
    useEcho<AgentMetrics>(`servers.${serverId}`, '.agent.metrics', (metrics) => onMetrics(serverId, metrics));
    return null;
}

/** The share of memory in use, or `null` before the server reports any. */
export function memoryPercent(metrics: Pick<AgentMetrics, 'mem_used' | 'mem_total'> | null): number | null {
    return metrics && metrics.mem_total > 0 ? (metrics.mem_used / metrics.mem_total) * 100 : null;
}

/**
 * Host usage pushed once a second over the private `servers.{id}` channel. Render `feeds`;
 * `metricsFor` answers `null` until a server has pushed. An agent connecting or dropping re-fetches
 * `statusProp`. With `reload`, a page without a connection re-fetches its `servers` prop instead.
 */
export function useLiveServerMetrics(
    serverIds: (number | null | undefined)[],
    { reload = false, statusProp }: { reload?: boolean; statusProp?: string } = {},
) {
    const [servers, setServers] = useState<Record<number, AgentMetrics>>({});
    const onMetrics = useCallback<OnMetrics>((serverId, metrics) => {
        setServers((previous) => ({ ...previous, [serverId]: metrics }));
    }, []);
    const onAgentStatus = useCallback(
        (serverId: number) => {
            // A dropped agent's last reading must not stay up as a live one.
            setServers(({ [serverId]: _stale, ...rest }) => rest);
            // Sent to everyone who may see the server, unlike the owner's dashboard invalidation.
            if (statusProp) router.reload({ only: [statusProp] });
        },
        [statusProp],
    );

    const connected = useContext(DashboardRealtimeConnected);
    const ids = [...new Set(serverIds.filter((id): id is number => id != null))];

    useEffect(() => {
        if (!reload || connected) return;
        const timer = window.setInterval(() => router.reload({ only: ['servers'] }), RELOAD_MS);
        return () => window.clearInterval(timer);
    }, [reload, connected]);

    const feeds = echoEnabled
        ? ids.map((id) => <Feed key={id} serverId={id} onMetrics={onMetrics} onAgentStatus={onAgentStatus} />)
        : null;

    const metricsFor = (serverId: number | null | undefined) => (serverId == null ? null : (servers[serverId] ?? null));

    return { metrics: servers, metricsFor, feeds };
}
