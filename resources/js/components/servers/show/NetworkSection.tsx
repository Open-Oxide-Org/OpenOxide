import { Link } from '@inertiajs/react';
import { Globe, Loader2, LogOut, Network, Plus, RefreshCw, TriangleAlert, Waypoints } from 'lucide-react';
import { type ReactNode, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { formatWhen, fullDate } from '../../../lib/deployment-format';
import { useStableCallback } from '../../../hooks/useStableCallback';
import { ConfirmDialog } from '../../ListKit';
import { PeerStatus } from '../../networks/PeerStatus';
import { INTERFACE, isSettling, type NetworkPeer, type PrivateNetwork } from '../../networks/types';
import { useNetworkRefresh } from '../../networks/useNetworkRefresh';
import { useNetworkRequest } from '../../networks/useNetworkRequest';
import { type ApiResult, swarmRequest } from '../../services/swarm/api';
import { Button } from '../../ui/button';
import { DotLabel } from '../../ui/dot-label';
import { iconOption } from '../../shared/OptionIcons';
import { SearchSelect } from '../../ui/search-select';
import { TableEmpty } from '../../ui/table';
import type { ClusterSnapshot, SwarmStatus } from '../swarmTypes';

type AddressSource = 'public' | 'mesh';

interface ServerNetwork {
    network: PrivateNetwork | null;
    peer: NetworkPeer | null;
    swarm_address_source: AddressSource;
    can_administer: boolean;
}

const SOURCE_LABEL: Record<AddressSource, string> = { public: 'Public address', mesh: 'Private network' };

/** Why the backend would refuse to change the Swarm address; `null` when it would not. */
function lockedReason(view: ServerNetwork, inCluster: boolean, status: SwarmStatus | null): string | null {
    if (inCluster) {
        if (!status) return 'The cluster has not been read yet.';
        if (!status.manager) return 'Only a manager can move its cluster.';
        if (status.nodes !== 1) return 'Only a one-node cluster can be moved.';
    }
    if (view.swarm_address_source === 'public' && view.peer?.status !== 'active') {
        return view.peer ? 'Available once the private network is up.' : 'Join the private network to use its address.';
    }
    return null;
}

export function NetworkSection({
    serverId,
    serverName,
    inCluster,
    active,
    headerSlot,
}: {
    serverId: number;
    serverName: string;
    inCluster: boolean;
    active: boolean;
    /** Where the page header takes this section's actions. */
    headerSlot: HTMLElement | null;
}) {
    const [result, setResult] = useState<ApiResult<ServerNetwork> | null>(null);
    const [swarm, setSwarm] = useState<SwarmStatus | null>(null);
    const [loading, setLoading] = useState(false);
    const [leaving, setLeaving] = useState(false);
    const [moving, setMoving] = useState<AddressSource | null>(null);
    const { send, processing } = useNetworkRequest();

    const load = useStableCallback(async () => {
        setLoading(true);
        const [network, cluster] = await Promise.all([
            swarmRequest<ServerNetwork>('GET', `/servers/${serverId}/network`),
            swarmRequest<{ snapshot: ClusterSnapshot | null }>('GET', `/servers/${serverId}/swarm`),
        ]);
        // A failed refresh keeps what is on screen.
        setResult((previous) => (network.ok || !previous?.ok ? network : previous));
        if (cluster.ok) setSwarm(cluster.data.snapshot?.overview?.status ?? null);
        setLoading(false);
    });

    useEffect(() => {
        if (!active) return;
        void load();
        const invalidated = () => void load();
        window.addEventListener('dashboard:networks-invalidated', invalidated);
        return () => window.removeEventListener('dashboard:networks-invalidated', invalidated);
    }, [active, load]);

    const view = result?.ok ? result.data : null;
    const peer = view?.peer ?? null;
    useNetworkRefresh(() => void load(), { active, settling: peer !== null && isSettling(peer) });

    if (result === null) {
        return (
            <TableEmpty
                className="appear-late flex-1"
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Reading the network…"
            />
        );
    }
    if (!result.ok || !view) {
        return (
            <TableEmpty
                title="The network could not be read"
                hint={result.ok ? undefined : result.message}
                action={
                    <Button type="button" variant="outline" size="sm" disabled={loading} onClick={() => void load()}>
                        <RefreshCw className={loading ? 'animate-spin' : undefined} /> Retry
                    </Button>
                }
            />
        );
    }

    const forced = peer?.status === 'removing';
    const leave = () => {
        const url = `/networks/${view.network?.id}/peers/${peer?.id}`;
        void send('DELETE', forced ? `${url}?force=1` : url, { onDone: () => void load() });
    };
    const move = (source: AddressSource, confirm: boolean) =>
        void send('POST', `/servers/${serverId}/swarm/address`, {
            body: { source, confirm },
            onDone: () => void load(),
        });

    const source = view.swarm_address_source;
    const locked = view.can_administer ? lockedReason(view, inCluster, swarm) : null;

    return (
        <div className="-m-1 flex min-h-0 flex-1 flex-col gap-8 overflow-y-auto p-1">
            {headerSlot &&
                createPortal(
                    <>
                        <Button
                            variant="outline"
                            size="icon"
                            className="size-8"
                            nativeButton={false}
                            aria-label="Open network"
                            title="Open network"
                            render={<Link href="/networks" />}
                        >
                            <Waypoints />
                        </Button>
                        {view.can_administer &&
                            (peer ? (
                                (!forced || peer.last_error) && (
                                    <Button
                                        type="button"
                                        variant="outline"
                                        size="sm"
                                        disabled={processing}
                                        onClick={() => setLeaving(true)}
                                    >
                                        <LogOut /> {forced ? 'Remove anyway' : 'Leave'}
                                    </Button>
                                )
                            ) : (
                                <Button
                                    size="sm"
                                    nativeButton={false}
                                    render={<Link href={`/networks?server=${serverId}`} />}
                                >
                                    <Plus /> Join
                                </Button>
                            ))}
                    </>,
                    headerSlot,
                )}

            <Facts title="Private network">
                <Fact label="Status">
                    {peer ? <PeerStatus peer={peer} /> : <DotLabel tone="muted">Not joined</DotLabel>}
                </Fact>
                {peer && view.network ? (
                    <>
                        <Fact label="Network">{view.network.name}</Fact>
                        <Fact label="Address" mono>
                            {peer.address}
                        </Fact>
                        <Fact label="Endpoint" mono>
                            {peer.endpoint_host ?? '—'}
                        </Fact>
                        <Fact label="Port" mono>
                            {peer.listen_port}/udp
                        </Fact>
                        <Fact label="Last handshake">
                            <span title={fullDate(peer.last_handshake_at)}>
                                {peer.last_handshake_at ? formatWhen(peer.last_handshake_at) : 'Never'}
                            </span>
                        </Fact>
                    </>
                ) : null}
                {peer?.last_error && (
                    <p role="note" className="flex items-start gap-2 py-3 text-xs/5 text-foreground">
                        <TriangleAlert aria-hidden className="mt-[3px] size-3.5 shrink-0 text-danger" />
                        <span className="min-w-0 break-words">{peer.last_error}</span>
                    </p>
                )}
            </Facts>

            <Facts title="Swarm address">
                <Fact label="Advertised address" mono={Boolean(swarm?.node_addr)}>
                    {swarm?.node_addr || (inCluster ? '—' : 'Not in a cluster')}
                </Fact>
                <Fact label="Source">
                    {view.can_administer && !locked ? (
                        <SearchSelect
                            className="w-44"
                            aria-label="Swarm address source"
                            value={source}
                            disabled={processing}
                            onValueChange={(next) => {
                                if (next === source) return;
                                if (inCluster) setMoving(next as AddressSource);
                                else move(next as AddressSource, false);
                            }}
                            options={(['public', 'mesh'] as const).map((value) =>
                                iconOption(value, SOURCE_LABEL[value], value === 'public' ? Globe : Network),
                            )}
                        />
                    ) : (
                        SOURCE_LABEL[source]
                    )}
                </Fact>
                {locked && <p className="py-3 text-xs/5 text-muted-foreground">{locked}</p>}
            </Facts>

            <ConfirmDialog
                open={leaving}
                onClose={() => setLeaving(false)}
                onConfirm={leave}
                title={forced ? 'Remove anyway' : 'Leave network'}
                description={
                    forced
                        ? `The other servers drop "${serverName}" at once. An unused ${INTERFACE} interface may stay on it.`
                        : `"${serverName}" leaves the private network. Its public address and SSH keep working.`
                }
                confirmLabel={forced ? 'Remove' : 'Leave'}
            />
            <ConfirmDialog
                open={moving !== null}
                onClose={() => setMoving(null)}
                onConfirm={() => moving && move(moving, true)}
                title="Move the Swarm"
                description={`The cluster is recreated on the ${moving === 'mesh' ? 'private network' : 'public'} address. Services can be interrupted while it restarts.`}
                confirmLabel="Move"
            />
        </div>
    );
}

function Facts({ title, children }: { title: string; children: ReactNode }) {
    return (
        <section className="shrink-0">
            <h3 className="pb-2 text-[13px] font-medium text-foreground">{title}</h3>
            <div className="divide-y divide-border/60 border-y border-border/60">{children}</div>
        </section>
    );
}

function Fact({ label, mono = false, children }: { label: string; mono?: boolean; children: ReactNode }) {
    return (
        <div className="flex min-h-11 min-w-0 items-center gap-4 py-1.5 text-[13px]">
            <span className="w-32 shrink-0 text-muted-foreground sm:w-44">{label}</span>
            <span className={mono ? 'min-w-0 truncate font-mono text-xs' : 'min-w-0 truncate'}>{children}</span>
        </div>
    );
}
