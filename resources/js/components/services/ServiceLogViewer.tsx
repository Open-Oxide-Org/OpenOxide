import { Boxes, Download, Loader2, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useEffectEvent, useRef, useState } from 'react';
import { followLogStream } from '../../lib/logStream';
import { parseComposeServiceNames, pastedCompose } from '../shared/compose';
import type { LiveContainer } from '../shared/liveContainers';
import { ServiceIcon } from '../shared/ServiceIcon';
import { SearchSelect, type SearchSelectOption } from '../ui/search-select';
import { LogViewer } from './LogViewer';
import { loadSwarmTasks, type SwarmTask, taskSlot } from './swarm/api';
import { SwarmTaskFeed } from '../shared/swarmTaskFeed';

interface LoggedService {
    id: number;
    server_id?: number | null;
    name: string;
    kind: string;
    compose_type: string | null;
    compose_yaml: string | null;
    repo_url?: string | null;
    source_type?: string | null;
    deploy_mode?: 'standalone' | 'swarm';
}

const ICON_BTN =
    'flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground disabled:cursor-default disabled:opacity-40';

const ALL = '';
/** Lines read at first, how many each "Load older" adds, and where it stops. */
const TAIL = 100;
const TAIL_STEP = 400;
const TAIL_MAX = 2000;
const ALL_OPTION: SearchSelectOption = {
    value: ALL,
    label: 'All containers',
    icon: <Boxes className="size-4" />,
};

/**
 * One choice per container, or per compose service of a Swarm stack, whose task containers are
 * replaced under new names. Options read as the compose service; the value stays what Docker knows.
 */
function containerOptions(service: LoggedService, containers: LiveContainer[]): SearchSelectOption[] {
    const swarm = service.compose_type?.toUpperCase() === 'STACK';
    const images = new Map(parseComposeServiceNames(pastedCompose(service)).map((s) => [s.name, s.image]));
    const sources = new Map(containers.map((c) => [swarm ? (c.service ?? c.name) : c.name, c.service ?? c.name]));
    const names = [...sources.values()];

    return [...sources]
        .map(([value, name]) => {
            const replicated = names.indexOf(name) !== names.lastIndexOf(name);
            return {
                value,
                label: replicated ? `${name} (${value.replace(`${service.id}-${name}-`, '')})` : name,
                icon: (
                    <ServiceIcon
                        key={name}
                        service={{ kind: 'compose', name, image: images.get(name) }}
                        className="size-4"
                    />
                ),
            };
        })
        .sort((a, b) => a.label.localeCompare(b.label, undefined, { numeric: true }));
}

/** A service's container output, re-read when the host says there is more, narrowable to one container of a compose stack. */
export function ServiceLogViewer({
    service,
    containers,
    className,
    initialContainer,
    initialReplica,
}: {
    service: LoggedService;
    /** `null` while the server has not answered, or cannot be reached. */
    containers: LiveContainer[] | null;
    className?: string;
    initialContainer?: string;
    initialReplica?: string;
}) {
    const [logs, setLogs] = useState('');
    const [tail, setTail] = useState(TAIL);
    const [loadedTail, setLoadedTail] = useState(TAIL);
    const [loading, setLoading] = useState(true);
    const [selected, setSelected] = useState<SearchSelectOption>(() =>
        initialContainer ? { value: initialContainer, label: initialContainer } : ALL_OPTION,
    );
    const [missing, setMissing] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const container = selected.value;
    // A Swarm service's logs are gathered from every node; one replica can be picked out of them.
    const swarm = service.deploy_mode === 'swarm' && service.kind !== 'compose';
    const [replica, setReplica] = useState(initialReplica ?? '');
    const [replicas, setReplicas] = useState<SwarmTask[]>([]);
    const readReplicas = () =>
        void loadSwarmTasks(service.id).then((result) => {
            if (result.ok) setReplicas(result.data.filter((t) => t.desired_state.toLowerCase() === 'running'));
        });

    const options = containerOptions(service, containers ?? []);
    // A choice stays listed while its container is being recreated or the server is unreachable.
    const current = [ALL_OPTION, ...options].find((o) => o.value === container);
    const source = container === ALL ? service.name : (current ?? selected).label;

    // One request at a time, so a slow response can never overwrite a newer one.
    const inFlight = useRef<AbortController | null>(null);
    // News that arrived during a request, which may not have included it.
    const stale = useRef(false);
    const [reloads, setReloads] = useState(0);

    const fetchLogs = useCallback(
        async function load() {
            if (inFlight.current) {
                stale.current = true;
                return;
            }
            const request = new AbortController();
            inFlight.current = request;
            try {
                const params = new URLSearchParams({ tail: String(tail) });
                if (container !== ALL) params.set('container', container);
                if (swarm && replica) params.set('replica', replica);
                const res = await fetch(`/services/${service.id}/logs?${params}`, {
                    headers: { Accept: 'application/json' },
                    signal: request.signal,
                });
                if (res.ok) {
                    const data = (await res.json()) as { logs?: string };
                    if (!request.signal.aborted) {
                        setLogs(data.logs || '');
                        setLoadedTail(tail);
                        setMissing(false);
                        setError(null);
                    }
                } else if (res.status === 404 && !request.signal.aborted) {
                    setLogs('');
                    setMissing(true);
                } else {
                    const data = (await res.json()) as { message?: string };
                    if (!request.signal.aborted) setError(data.message ?? 'Failed to fetch logs.');
                }
            } catch {
                // Output already shown stays through a transient failure.
                if (!request.signal.aborted) setError('Failed to fetch logs.');
            } finally {
                if (inFlight.current === request) {
                    inFlight.current = null;
                    setLoading(false);
                    if (stale.current) {
                        stale.current = false;
                        void load();
                    }
                }
            }
        },
        [service.id, container, swarm, replica, tail],
    );

    useEffect(() => {
        void fetchLogs();
        return () => {
            stale.current = false;
            inFlight.current?.abort();
            inFlight.current = null;
        };
    }, [fetchLogs]);

    const followed = new URLSearchParams();
    if (container !== ALL) followed.set('container', container);
    if (swarm && replica) followed.set('replica', replica);
    const streamUrl = `/services/${service.id}/logs/stream?${followed}`;
    // A follow ends with its container, so a change in what runs starts a new one.
    const running = (containers ?? [])
        .map((c) => `${c.name}:${c.state}`)
        .sort()
        .join();
    const grown = useEffectEvent(() => void fetchLogs());

    useEffect(() => followLogStream(streamUrl, () => grown()), [streamUrl, running, reloads]);

    const selectContainer = (value: string) => {
        const next = [ALL_OPTION, ...options].find((o) => o.value === value);
        if (!next || value === container) return;
        setLogs('');
        setTail(TAIL);
        setMissing(false);
        setError(null);
        setLoading(true);
        setSelected(next);
    };

    const handleDownload = () => {
        const blob = new Blob([logs], { type: 'text/plain;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `${source}-logs.txt`;
        a.click();
        URL.revokeObjectURL(url);
    };

    return (
        <>
            {swarm && (
                <SwarmTaskFeed
                    key={service.id}
                    serviceId={service.id}
                    serverIds={[service.server_id ?? null, ...replicas.map((t) => t.server_id)]}
                    pollMs={15_000}
                    read={readReplicas}
                />
            )}
            <LogViewer
                logs={logs}
                live
                older={{
                    // A read shorter than asked for is the whole log.
                    has: loadedTail < TAIL_MAX && logs.trimEnd().split('\n').length >= loadedTail,
                    loading: tail !== loadedTail,
                    load: () => setTail((lines) => Math.min(lines + TAIL_STEP, TAIL_MAX)),
                }}
                className={className}
                emptyText={
                    loading ? (
                        <span className="flex items-center gap-2">
                            <Loader2 className="size-3.5 animate-spin" />
                            Connecting to '{source}' log stream...
                        </span>
                    ) : missing ? (
                        `'${source}' is not running in this stack. Its logs return when it does.`
                    ) : (
                        (error ?? `No log entries for '${source}'. The container may be stopped or still starting.`)
                    )
                }
                filter={
                    swarm ? (
                        <SearchSelect
                            aria-label="Replica"
                            className="h-8 w-44 rounded-md border-border bg-transparent px-2.5 font-mono text-xs shadow-none hover:bg-muted/60 data-popup-open:bg-muted/60"
                            searchPlaceholder="Search replicas…"
                            searchable
                            value={replica}
                            onValueChange={(value) => {
                                setLogs('');
                                setLoading(true);
                                setTail(TAIL);
                                setReplica(value);
                            }}
                            options={[
                                { value: '', label: 'All replicas', icon: <Boxes className="size-4" /> },
                                ...replicas.map((task) => ({
                                    value: taskSlot(task),
                                    label: `Replica ${taskSlot(task)} · ${task.node}`,
                                })),
                            ]}
                        />
                    ) : (
                        service.kind === 'compose' && (
                            <SearchSelect
                                aria-label="Container"
                                className="h-8 w-44 rounded-md border-border bg-transparent px-2.5 font-mono text-xs shadow-none hover:bg-muted/60 data-popup-open:bg-muted/60"
                                searchable
                                searchPlaceholder="Search containers…"
                                value={container}
                                onValueChange={selectContainer}
                                options={[ALL_OPTION, ...options, ...(current ? [] : [selected])]}
                            />
                        )
                    )
                }
                actions={
                    <>
                        <button
                            type="button"
                            onClick={() => {
                                setReloads((count) => count + 1);
                                void fetchLogs();
                            }}
                            aria-label="Reload logs"
                            className={ICON_BTN}
                        >
                            <RefreshCw className="size-3.5" />
                        </button>
                        <button
                            type="button"
                            onClick={handleDownload}
                            disabled={!logs}
                            aria-label="Download logs"
                            className={ICON_BTN}
                        >
                            <Download className="size-3.5" />
                        </button>
                    </>
                }
            />
        </>
    );
}
