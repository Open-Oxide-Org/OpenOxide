import { useEcho } from '@laravel/echo-react';
import { useEffect, useEffectEvent, useRef } from 'react';
import { useInvalidation, useLiveUpdates } from '../../hooks/useLiveUpdates';
import type { LiveContainer } from './liveContainers';

/** A task is reported a moment after its container, so a change is read at once and again shortly after. */
const READ_AFTER_MS = [500, 5_000];

interface Sample {
    sequence: number;
    part: number;
    parts: number;
    containers: LiveContainer[];
}

/** What a task listing would show differently; usage figures change with every sample. */
const shape = (containers: LiveContainer[]) =>
    containers
        .map((c) => `${c.name} ${c.state} ${c.health ?? ''} ${c.started_at ?? ''}`)
        .sort()
        .join('\n');

function Node({ serverId, serviceId, onChange }: { serverId: number; serviceId: number; onChange: () => void }) {
    const pending = useRef<{ sequence: number; containers: LiveContainer[] }>({ sequence: -1, containers: [] });
    const seen = useRef<string>(undefined);
    useEcho<Sample>(`servers.${serverId}`, '.containers.sampled', (sample) => {
        if (sample.part === 0) pending.current = { sequence: sample.sequence, containers: [] };
        if (pending.current.sequence !== sample.sequence) return;
        pending.current.containers.push(...sample.containers);
        if (sample.part !== sample.parts - 1) return;
        const next = shape(pending.current.containers.filter((c) => c.service_id === serviceId));
        if (next !== seen.current) onChange();
        seen.current = next;
    });
    return null;
}

/**
 * Calls `read` for a Swarm service's tasks: once, then whenever a node's containers or the service
 * change. Without pushed updates it reads every `pollMs`. A hidden tab reads when it is shown again.
 */
export function SwarmTaskFeed({
    serviceId,
    serverIds,
    pollMs,
    read,
}: {
    serviceId: number;
    /** The nodes the tasks run on. */
    serverIds: (number | null)[];
    pollMs: number;
    read: () => void;
}) {
    const live = useLiveUpdates();
    const missed = useRef(false);
    const timers = useRef<number[]>([]);

    const readVisible = useEffectEvent(() => {
        if (document.hidden) missed.current = true;
        else read();
    });

    const changed = () => {
        timers.current.forEach(clearTimeout);
        timers.current = READ_AFTER_MS.map((delay) => window.setTimeout(() => readVisible(), delay));
    };
    useInvalidation('services', (event) => {
        if ((event.service_id ?? event.id) === serviceId) changed();
    });
    useInvalidation('deployments', (event) => {
        if (event.service_id === serviceId) changed();
    });

    useEffect(() => {
        readVisible();
        const timer = live ? undefined : window.setInterval(() => readVisible(), pollMs);
        return () => window.clearInterval(timer);
    }, [serviceId, live, pollMs]);

    useEffect(() => {
        const shown = () => {
            if (document.hidden || !missed.current) return;
            missed.current = false;
            readVisible();
        };
        document.addEventListener('visibilitychange', shown);
        return () => {
            document.removeEventListener('visibilitychange', shown);
            timers.current.forEach(clearTimeout);
        };
    }, []);

    if (!live) return null;
    return [...new Set(serverIds.filter((id) => id !== null))].map((id) => (
        <Node key={id} serverId={id} serviceId={serviceId} onChange={changed} />
    ));
}
