import {
    ArrowDown,
    ArrowUp,
    Clock,
    Info,
    Laptop,
    MapPin,
    Power,
    PowerOff,
    QrCode,
    RotateCw,
    Server,
    Trash2,
} from 'lucide-react';
import { formatWhen, fullDate } from '../../lib/deployment-format';
import { RowMenu } from '../ListKit';
import { formatBytes } from '../shared/serviceStats';
import { DropdownMenuItem, DropdownMenuSeparator } from '../ui/dropdown';
import { DataTable, PaginationFooter, RowAction, RowActions, Td, Th, Tr, usePagination } from '../ui/table';
import { PeerStatus } from './PeerStatus';
import { type NetworkPeer, peerEndpoint, peerState } from './types';

export interface PeerActions {
    onDetails: (peer: NetworkPeer) => void;
    onRetry: () => void;
    onConfig: (peer: NetworkPeer) => void;
    onToggle: (peer: NetworkPeer) => void;
    onRemove: (peer: NetworkPeer) => void;
}

export function PeersTable({
    peers,
    canManage,
    busy,
    actions,
}: {
    peers: NetworkPeer[];
    canManage: boolean;
    busy: boolean;
    actions: PeerActions;
}) {
    const pagination = usePagination(peers, 'network-peers');

    return (
        <DataTable
            storageKey="network-peers"
            minWidth={0}
            footer={<PaginationFooter pagination={pagination} noun="peer" />}
            head={
                <>
                    <Th first>Name</Th>
                    <Th width={94} className="max-md:hidden">
                        Type
                    </Th>
                    <Th width={120} icon={<MapPin className="size-3.5" />} className="max-sm:hidden">
                        Address
                    </Th>
                    <Th width={176} icon={<Server className="size-3.5" />} className="max-lg:hidden">
                        Endpoint
                    </Th>
                    <Th width={116}>Status</Th>
                    <Th width={150} icon={<Clock className="size-3.5" />} className="max-md:hidden">
                        Last handshake
                    </Th>
                    <Th width={104} icon={<ArrowDown className="size-3.5" />} className="max-xl:hidden">
                        <span title="Since tunnel start">Received</span>
                    </Th>
                    <Th width={90} icon={<ArrowUp className="size-3.5" />} className="max-xl:hidden">
                        <span title="Since tunnel start">Sent</span>
                    </Th>
                    <Th width={88}>Actions</Th>
                </>
            }
        >
            {pagination.paged.map((peer) => {
                const server = peer.kind === 'server';
                const TypeIcon = server ? Server : Laptop;
                const endpoint = peerEndpoint(peer);
                return (
                    <Tr key={peer.id} onClick={server ? () => actions.onDetails(peer) : undefined}>
                        <Td first height={44}>
                            <span className="truncate font-medium text-foreground" title={peer.name}>
                                {peer.name}
                            </span>
                        </Td>
                        <Td muted height={44} className="max-md:hidden">
                            <TypeIcon aria-hidden className="size-3.5 shrink-0" />
                            <span className="truncate">{server ? 'Server' : 'Device'}</span>
                        </Td>
                        <Td mono height={44} className="max-sm:hidden">
                            {peer.address}
                        </Td>
                        <Td mono muted height={44} className="max-lg:hidden">
                            <span className="truncate" title={endpoint ?? 'Others cannot dial this peer'}>
                                {endpoint ?? '—'}
                            </span>
                        </Td>
                        <Td height={44}>
                            <PeerStatus peer={peer} />
                        </Td>
                        <Td muted height={44} className="max-md:hidden">
                            <span className="truncate" title={fullDate(peer.last_handshake_at)}>
                                {peer.last_handshake_at ? formatWhen(peer.last_handshake_at) : 'Never'}
                            </span>
                        </Td>
                        <Td muted height={44} className="max-xl:hidden">
                            {formatBytes(peer.rx_bytes)}
                        </Td>
                        <Td muted height={44} className="max-xl:hidden">
                            {formatBytes(peer.tx_bytes)}
                        </Td>
                        <Td height={44}>
                            {server ? (
                                <ServerActions peer={peer} canManage={canManage} busy={busy} actions={actions} />
                            ) : (
                                canManage &&
                                peer.status !== 'removing' && (
                                    <DeviceActions peer={peer} busy={busy} actions={actions} />
                                )
                            )}
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}

interface RowProps {
    peer: NetworkPeer;
    busy: boolean;
    actions: PeerActions;
}

function ServerActions({ peer, canManage, busy, actions }: RowProps & { canManage: boolean }) {
    const retryable = ['failed', 'pending'].includes(peerState(peer));
    return (
        <RowActions>
            <RowAction label={`Details of ${peer.name}`} onClick={() => actions.onDetails(peer)}>
                <Info className="size-3.5" />
            </RowAction>
            {canManage && (
                <RowMenu label={peer.name}>
                    <DropdownMenuItem
                        className="gap-2 text-xs"
                        disabled={!retryable || busy}
                        onClick={() => actions.onRetry()}
                    >
                        <RotateCw className="size-3.5" /> Retry
                    </DropdownMenuItem>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem
                        variant="destructive"
                        className="gap-2 text-xs"
                        disabled={busy}
                        onClick={() => actions.onRemove(peer)}
                    >
                        <Trash2 className="size-3.5" />
                        {peer.status === 'removing' ? 'Remove anyway' : 'Remove'}
                    </DropdownMenuItem>
                </RowMenu>
            )}
        </RowActions>
    );
}

function DeviceActions({ peer, busy, actions }: RowProps) {
    const PowerIcon = peer.enabled ? PowerOff : Power;
    return (
        <RowActions>
            <RowAction
                label={peer.config_outdated ? 'Servers changed: update the config on this device' : 'Config / QR'}
                onClick={() => actions.onConfig(peer)}
            >
                <QrCode className={peer.config_outdated ? 'size-3.5 text-warning' : 'size-3.5'} />
            </RowAction>
            <RowMenu label={peer.name}>
                <DropdownMenuItem className="gap-2 text-xs" onClick={() => actions.onConfig(peer)}>
                    <QrCode className="size-3.5" /> {peer.config_outdated ? 'Update config' : 'Config / QR'}
                </DropdownMenuItem>
                <DropdownMenuItem className="gap-2 text-xs" disabled={busy} onClick={() => actions.onToggle(peer)}>
                    <PowerIcon className="size-3.5" /> {peer.enabled ? 'Disable' : 'Enable'}
                </DropdownMenuItem>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                    variant="destructive"
                    className="gap-2 text-xs"
                    disabled={busy}
                    onClick={() => actions.onRemove(peer)}
                >
                    <Trash2 className="size-3.5" /> Remove
                </DropdownMenuItem>
            </RowMenu>
        </RowActions>
    );
}
