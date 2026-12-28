import type { AgentStatus } from '../types/agent';

/** The picker value to start with: an online server if there is one, '' when there are none. */
export function defaultServerId(servers: { id: number; status: string }[]): string {
    const server = servers.find((s) => s.status === 'online') ?? servers[0];
    return server ? String(server.id) : '';
}

interface Reachability {
    status: 'pending' | 'online' | 'offline';
    transport?: 'auto' | 'agent' | 'ssh';
    agent_version?: string | null;
    agent_status?: AgentStatus;
}

/** Whether the server relies on an agent that is gone, though SSH may still reach the host. */
export function isAgentLost({ transport, agent_version, agent_status }: Reachability) {
    return (
        transport !== 'ssh' && !!agent_version && (agent_status === 'disconnected' || agent_status === 'unreachable')
    );
}

/** The status people see; `Server::shown_status` answers the API the same way. */
export function shownStatus(server: Reachability): Reachability['status'] {
    return server.status === 'online' && isAgentLost(server) ? 'offline' : server.status;
}

export type ServerRoute = 'agent' | 'updating' | 'fallback' | 'disconnected' | 'ssh';

/** How the panel reaches the server right now. Takes the stored status, not the shown one: SSH may outlive the agent. */
export function serverRoute(server: Reachability): ServerRoute {
    const { status, transport, agent_version, agent_status } = server;
    if (transport === 'ssh' || (transport !== 'agent' && !agent_version)) return 'ssh';
    if (agent_status === 'connected') return 'agent';
    if (agent_status === 'updating') return 'updating';
    // An agent-only server never falls back.
    return transport !== 'agent' && status === 'online' ? 'fallback' : 'disconnected';
}

/** `Ubuntu 26.04.1 LTS` as `Ubuntu 26.04`, `Debian GNU/Linux 12 (bookworm)` as `Debian 12`. */
export function shortOsName(osInfo: string): string {
    return osInfo
        .replace(/\s*\([^)]*\)/g, '')
        .replace(/\s+(?:GNU\/)?Linux(?=\s+v?\d)/i, '')
        .replace(/\s+LTS\b/i, '')
        .replace(/(\d+\.\d+)\.\d+/, '$1')
        .trim();
}
