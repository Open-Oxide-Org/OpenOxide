import { describe, expect, it } from 'vite-plus/test';
import { canReach, isSettling, type NetworkPeer, peerReason, peerState } from './types';

const NOW = Date.parse('2026-12-28T12:00:00Z');

const peer = (change: Partial<NetworkPeer> = {}): NetworkPeer => ({
    id: 1,
    kind: 'server',
    server_id: 2,
    name: 'web-1',
    public_key: 'key',
    address: '10.210.0.1',
    endpoint_host: '203.0.113.9',
    listen_port: 51820,
    enabled: true,
    status: 'active',
    last_error: null,
    last_handshake_at: '2026-12-28T11:59:00Z',
    rx_bytes: 0,
    tx_bytes: 0,
    holds_key: true,
    config_outdated: false,
    behind: false,
    ...change,
});

describe('peerState', () => {
    it('is connected while the last handshake is fresh, and idle after', () => {
        expect(peerState(peer(), NOW)).toBe('connected');
        expect(peerState(peer({ last_handshake_at: '2026-12-28T11:56:00Z' }), NOW)).toBe('idle');
        expect(peerState(peer({ last_handshake_at: null }), NOW)).toBe('idle');
    });

    it('puts work in progress before the handshake', () => {
        expect(peerState(peer({ behind: true }), NOW)).toBe('pending');
        expect(peerState(peer({ status: 'applying' }), NOW)).toBe('applying');
        expect(peerState(peer({ status: 'failed', behind: true }), NOW)).toBe('failed');
    });

    it('shows a turned off device as disabled', () => {
        expect(peerState(peer({ kind: 'device', enabled: false }), NOW)).toBe('disabled');
    });
});

it('explains a failure with what the host said', () => {
    expect(peerReason(peer({ status: 'failed', last_error: 'No systemd' }))).toBe('No systemd');
});

it('settles while a sync still has to change the peer', () => {
    expect(isSettling(peer({ status: 'removing' }))).toBe(true);
    expect(isSettling(peer({ status: 'failed' }))).toBe(false);
});

it('needs one dialable side for a direct path', () => {
    const hidden = peer({ endpoint_host: null });
    expect(canReach(hidden, peer())).toBe(true);
    expect(canReach(hidden, hidden)).toBe(false);
});
