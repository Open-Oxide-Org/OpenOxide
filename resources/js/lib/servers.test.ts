import { describe, expect, it } from 'vite-plus/test';
import { isAgentLost, serverRoute, shortOsName, shownStatus } from './servers';

const agentManaged = { status: 'online', transport: 'auto', agent_version: '1.0.0' } as const;

describe('shownStatus', () => {
    it('reads a server with a dropped agent as offline', () => {
        expect(shownStatus({ ...agentManaged, agent_status: 'disconnected' })).toBe('offline');
        expect(shownStatus({ ...agentManaged, agent_status: 'unreachable' })).toBe('offline');
    });

    it('keeps a connected or updating agent online', () => {
        expect(shownStatus({ ...agentManaged, agent_status: 'connected' })).toBe('online');
        expect(shownStatus({ ...agentManaged, agent_status: 'updating' })).toBe('online');
    });

    it('leaves SSH servers alone', () => {
        expect(shownStatus({ status: 'online', agent_status: 'disconnected' })).toBe('online');
        expect(isAgentLost({ ...agentManaged, transport: 'ssh', agent_status: 'disconnected' })).toBe(false);
    });
});

describe('serverRoute', () => {
    it('follows a live agent', () => {
        expect(serverRoute({ ...agentManaged, agent_status: 'connected' })).toBe('agent');
        expect(serverRoute({ ...agentManaged, agent_status: 'updating' })).toBe('updating');
    });

    it('falls back to SSH only where SSH still answers and is allowed', () => {
        expect(serverRoute({ ...agentManaged, agent_status: 'disconnected' })).toBe('fallback');
        expect(serverRoute({ ...agentManaged, status: 'offline', agent_status: 'disconnected' })).toBe('disconnected');
        expect(serverRoute({ ...agentManaged, transport: 'agent', agent_status: 'disconnected' })).toBe('disconnected');
    });

    it('reads servers without an agent as SSH only', () => {
        expect(serverRoute({ status: 'online', transport: 'auto', agent_status: 'disconnected' })).toBe('ssh');
        expect(serverRoute({ ...agentManaged, transport: 'ssh', agent_status: 'connected' })).toBe('ssh');
    });
});

describe('shortOsName', () => {
    it.each([
        ['Ubuntu 26.04.1 LTS', 'Ubuntu 26.04'],
        ['Debian GNU/Linux 12 (bookworm)', 'Debian 12'],
        ['Fedora Linux 45 (Workstation Edition)', 'Fedora 45'],
        ['Alpine Linux v3.20.3', 'Alpine v3.20'],
        ['Arch Linux', 'Arch Linux'],
    ])('shortens %s', (full, short) => {
        expect(shortOsName(full)).toBe(short);
    });
});
