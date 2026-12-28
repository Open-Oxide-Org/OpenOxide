import { DotLabel } from '../ui/dot-label';
import { type NetworkPeer, PEER_STATES, peerReason, peerState } from './types';

export function PeerStatus({ peer }: { peer: NetworkPeer }) {
    const { label, tone, pulse } = PEER_STATES[peerState(peer)];
    return (
        <DotLabel tone={tone} pulse={pulse} title={peerReason(peer)}>
            {label}
        </DotLabel>
    );
}
