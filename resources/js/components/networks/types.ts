import type { DotTone } from '../ui/dot-label';

export const DEFAULT_CIDR = '10.210.0.0/24';
export const DEFAULT_PORT = 51820;
/** The interface every member uses; the panel never touches another one. */
export const INTERFACE = 'oxwg0';

export interface PrivateNetwork {
    id: number;
    name: string;
    cidr: string;
    listen_port: number;
    mtu: number;
    revision: number;
}

export interface NetworkPeer {
    id: number;
    kind: 'server' | 'device';
    server_id: number | null;
    name: string;
    public_key: string;
    address: string;
    endpoint_host: string | null;
    listen_port: number;
    enabled: boolean;
    status: 'pending' | 'applying' | 'active' | 'removing' | 'failed';
    last_error: string | null;
    last_handshake_at: string | null;
    rx_bytes: number;
    tx_bytes: number;
    /** Whether the panel holds this peer's private key. */
    holds_key: boolean;
    /** The device's downloaded config no longer matches the servers. */
    config_outdated: boolean;
    /** The server has not taken the latest change. */
    behind: boolean;
}

export interface AvailableServer {
    id: number;
    name: string;
}

export type PeerState = 'connected' | 'idle' | 'applying' | 'pending' | 'failed' | 'disabled' | 'removing';

export const PEER_STATES: Record<PeerState, { label: string; tone: DotTone; pulse?: boolean }> = {
    connected: { label: 'Connected', tone: 'success' },
    idle: { label: 'Idle', tone: 'muted' },
    applying: { label: 'Applying', tone: 'info', pulse: true },
    pending: { label: 'Pending', tone: 'warning' },
    failed: { label: 'Failed', tone: 'danger' },
    disabled: { label: 'Disabled', tone: 'muted' },
    removing: { label: 'Removing', tone: 'warning' },
};

/** WireGuard renews a used tunnel within three minutes, so an older handshake means no traffic. */
const HANDSHAKE_FRESH_MS = 3 * 60_000;

export function peerState(peer: NetworkPeer, now = Date.now()): PeerState {
    if (peer.status !== 'active') return peer.status;
    if (!peer.enabled) return 'disabled';
    if (peer.behind) return 'pending';
    const seen = peer.last_handshake_at ? Date.parse(peer.last_handshake_at) : 0;
    return now - seen < HANDSHAKE_FRESH_MS ? 'connected' : 'idle';
}

/** Why a peer is in its state, for the status tooltip. */
export function peerReason(peer: NetworkPeer): string | undefined {
    if (peer.last_error) return peer.last_error;
    const state = peerState(peer);
    if (state === 'pending') return 'Waiting for the server to take the latest change.';
    if (state === 'idle') return 'No handshake in the last 3 minutes.';
    return undefined;
}

/** The next sync changes it, so pages ask again sooner. */
export const isSettling = (peer: NetworkPeer) => ['applying', 'pending', 'removing'].includes(peerState(peer));

export const peerEndpoint = (peer: NetworkPeer) =>
    peer.endpoint_host ? `${peer.endpoint_host}:${peer.listen_port}` : null;

/** Without a relay, one of the two has to be dialable. */
export const canReach = (left: NetworkPeer, right: NetworkPeer) => Boolean(left.endpoint_host || right.endpoint_host);
