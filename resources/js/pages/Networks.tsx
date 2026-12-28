import { Head, router } from '@inertiajs/react';
import { Activity, Laptop, Layers, Plus, Server, Settings, Waypoints } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import {
    ClearFilters,
    ConfirmDialog,
    FilterMenu,
    ListRegion,
    SectionHeader,
    Toolbar,
    ToolbarSearch,
} from '../components/ListKit';
import { AddDeviceSheet } from '../components/networks/AddDeviceSheet';
import { AddServerSheet } from '../components/networks/AddServerSheet';
import { CreateNetworkSheet } from '../components/networks/CreateNetworkSheet';
import { DeviceConfigSheet } from '../components/networks/DeviceConfigSheet';
import { NetworkSettingsSheet } from '../components/networks/NetworkSettingsSheet';
import { PeerSheet } from '../components/networks/PeerSheet';
import { type PeerActions, PeersTable } from '../components/networks/PeersTable';
import {
    type AvailableServer,
    INTERFACE,
    isSettling,
    type NetworkPeer,
    PEER_STATES,
    peerEndpoint,
    type PeerState,
    peerState,
    type PrivateNetwork,
} from '../components/networks/types';
import { useNetworkRefresh } from '../components/networks/useNetworkRefresh';
import { useNetworkRequest } from '../components/networks/useNetworkRequest';
import { allOption, dotOption, iconOption } from '../components/shared/OptionIcons';
import { Button } from '../components/ui/button';
import { TableEmpty } from '../components/ui/table';

type TypeFilter = 'all' | NetworkPeer['kind'];
type StateFilter = 'all' | PeerState;

type OpenSheet =
    | { kind: 'create' | 'device' | 'settings' }
    | { kind: 'server'; server: number | null }
    | { kind: 'peer'; peer: NetworkPeer }
    | { kind: 'config'; device: { id: number; name: string } };

const STATES = Object.keys(PEER_STATES) as PeerState[];

const refresh = () => router.reload({ only: ['network', 'peers', 'availableServers'] });

export default function Networks({
    network,
    peers,
    availableServers,
    canManage,
}: {
    network: PrivateNetwork | null;
    peers: NetworkPeer[];
    availableServers: AvailableServer[];
    canManage: boolean;
}) {
    const [search, setSearch] = useState('');
    const [type, setType] = useState<TypeFilter>('all');
    const [state, setState] = useState<StateFilter>('all');
    // The sheet stays mounted while it slides out, and `onClosed` then drops it with all it held.
    const [sheet, setSheet] = useState<OpenSheet | null>(null);
    const [sheetOpen, setSheetOpen] = useState(false);
    const [removing, setRemoving] = useState<NetworkPeer | null>(null);
    const { send, processing } = useNetworkRequest();

    const openSheet = useCallback((next: OpenSheet) => {
        setSheet(next);
        setSheetOpen(true);
    }, []);
    const sheetProps = {
        open: sheetOpen,
        onClose: () => setSheetOpen(false),
        onClosed: () => setSheet(null),
    };

    useNetworkRefresh(refresh, { active: network !== null, settling: peers.some(isSettling) });

    // A server's page links here to add that server.
    useEffect(() => {
        const id = Number(new URLSearchParams(window.location.search).get('server'));
        if (!id) return;
        if (canManage) openSheet(network ? { kind: 'server', server: id } : { kind: 'create' });
        // Through the router, so its next refresh does not bring the parameter back.
        router.replace({ url: '/networks', preserveState: true, preserveScroll: true });
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, []);

    const query = search.trim().toLowerCase();
    const filtering = query !== '' || type !== 'all' || state !== 'all';
    const filtered = useMemo(
        () =>
            peers.filter(
                (peer) =>
                    (type === 'all' || peer.kind === type) &&
                    (state === 'all' || peerState(peer) === state) &&
                    `${peer.name} ${peer.address} ${peerEndpoint(peer) ?? ''}`.toLowerCase().includes(query),
            ),
        [peers, type, state, query],
    );

    const counted = (matches: (peer: NetworkPeer) => boolean) => ({
        detail: String(peers.filter(matches).length),
        inlineDetail: true,
    });
    const typeOptions = [
        { ...allOption<TypeFilter>('all', 'All types', Layers), ...counted(() => true) },
        { ...iconOption<TypeFilter>('server', 'Server', Server), ...counted((peer) => peer.kind === 'server') },
        { ...iconOption<TypeFilter>('device', 'Device', Laptop), ...counted((peer) => peer.kind === 'device') },
    ];
    const stateOptions = [
        { ...allOption<StateFilter>('all', 'All statuses', Activity), ...counted(() => true) },
        ...STATES.map((value) => ({
            ...dotOption(value, PEER_STATES[value].label, PEER_STATES[value].tone),
            ...counted((peer) => peerState(peer) === value),
            value,
        })),
    ];

    const clear = () => {
        setSearch('');
        setType('all');
        setState('all');
    };

    const actions: PeerActions = {
        onDetails: (peer) => openSheet({ kind: 'peer', peer }),
        onConfig: (device) => openSheet({ kind: 'config', device }),
        onRemove: setRemoving,
        onRetry: () => void send('POST', `/networks/${network?.id}/syncs`, { onDone: refresh }),
        onToggle: (peer) =>
            void send('PATCH', `/networks/${network?.id}/peers/${peer.id}`, {
                body: { enabled: !peer.enabled },
                onDone: refresh,
            }),
    };

    // A server that never answers keeps its row; asking again forgets it without the host.
    const forced = removing?.status === 'removing';
    const remove = () => {
        if (!removing) return;
        const url = `/networks/${network?.id}/peers/${removing.id}`;
        void send('DELETE', forced ? `${url}?force=1` : url, { onDone: refresh });
    };

    return (
        <>
            <Head title="Network" />
            <SectionHeader
                title={network?.name ?? 'Network'}
                description={
                    network ? (
                        <span className="font-mono">
                            {network.cidr} · {INTERFACE}
                        </span>
                    ) : (
                        'A private WireGuard mesh across your servers and devices.'
                    )
                }
                action={
                    network &&
                    canManage && (
                        <>
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                aria-label="Settings"
                                title="Settings"
                                onClick={() => openSheet({ kind: 'settings' })}
                            >
                                <Settings />
                            </Button>
                            <Button
                                type="button"
                                variant="outline"
                                size="icon"
                                aria-label="Add device"
                                title="Add device"
                                onClick={() => openSheet({ kind: 'device' })}
                            >
                                <Laptop />
                            </Button>
                            <Button
                                type="button"
                                className="h-9 gap-1.5"
                                aria-label="Add server"
                                title="Add server"
                                onClick={() => openSheet({ kind: 'server', server: null })}
                            >
                                <Plus className="size-3.5" />
                                <span className="max-sm:hidden">Add server</span>
                            </Button>
                        </>
                    )
                }
            />

            <Toolbar>
                <ToolbarSearch value={search} onChange={setSearch} placeholder="Search peers..." />
                <FilterMenu title="Type" value={type} options={typeOptions} onChange={setType} />
                <FilterMenu title="Status" value={state} options={stateOptions} onChange={setState} />
                {filtering && <ClearFilters onClick={clear} />}
            </Toolbar>

            <ListRegion>
                {!network ? (
                    <TableEmpty
                        icon={<Waypoints className="size-8" strokeWidth={1.5} />}
                        title="Connect your servers privately"
                        hint={
                            canManage
                                ? 'Servers and devices reach each other over encrypted WireGuard.'
                                : 'A workspace admin can create the private network.'
                        }
                        action={
                            canManage && (
                                <Button type="button" className="h-9" onClick={() => openSheet({ kind: 'create' })}>
                                    Create network
                                </Button>
                            )
                        }
                    />
                ) : filtered.length === 0 ? (
                    <TableEmpty
                        icon={<Waypoints className="size-8" strokeWidth={1.5} />}
                        title={peers.length ? 'No peers match' : 'No peers yet'}
                        hint={
                            peers.length
                                ? 'Try a different search or filter.'
                                : 'Add a server first, then your devices.'
                        }
                    />
                ) : (
                    <PeersTable peers={filtered} canManage={canManage} busy={processing} actions={actions} />
                )}
            </ListRegion>

            {sheet?.kind === 'create' && <CreateNetworkSheet {...sheetProps} />}
            {network && sheet?.kind === 'settings' && (
                <NetworkSettingsSheet
                    {...sheetProps}
                    network={network}
                    hasServers={peers.some((peer) => peer.kind === 'server')}
                />
            )}
            {network && sheet?.kind === 'server' && (
                <AddServerSheet
                    {...sheetProps}
                    network={network}
                    servers={availableServers}
                    initialServer={sheet.server}
                    onAdded={refresh}
                />
            )}
            {network && sheet?.kind === 'device' && (
                <AddDeviceSheet
                    {...sheetProps}
                    network={network}
                    onAdded={(device) => {
                        refresh();
                        openSheet({ kind: 'config', device });
                    }}
                />
            )}
            {network && sheet?.kind === 'config' && (
                <DeviceConfigSheet {...sheetProps} network={network} device={sheet.device} onViewed={refresh} />
            )}
            {network && sheet?.kind === 'peer' && (
                <PeerSheet
                    {...sheetProps}
                    network={network}
                    peer={peers.find(({ id }) => id === sheet.peer.id) ?? sheet.peer}
                    peers={peers}
                    canManage={canManage}
                    onChanged={refresh}
                />
            )}
            <ConfirmDialog
                open={removing !== null}
                onClose={() => setRemoving(null)}
                onConfirm={remove}
                title={forced ? 'Remove anyway' : removing?.kind === 'device' ? 'Remove device' : 'Remove server'}
                description={
                    forced
                        ? `The other servers drop "${removing?.name}" at once. An unused ${INTERFACE} interface may stay on it.`
                        : removing?.kind === 'device'
                          ? `"${removing.name}" loses access to the private network.`
                          : `"${removing?.name}" leaves the private network. Its public address and SSH keep working.`
                }
                confirmLabel="Remove"
            />
        </>
    );
}
