import { ServerOptionIcon } from '../OsLogo';
import { StatusDot } from '../shared/OptionIcons';
import type { AgentServer } from './AgentsTab';

const STATUS_TONES = { online: 'success', offline: 'danger', pending: 'muted' } as const;

export function ServerIcons({ server }: { server: AgentServer }) {
    return (
        <span className="flex shrink-0 items-center gap-1" title={server.status}>
            <StatusDot tone={STATUS_TONES[server.status]} />
            <ServerOptionIcon server={{ os_info: server.osInfo }} />
        </span>
    );
}

export const serverDetail = (server: AgentServer) => `#${server.id} · ${server.host}`;

/** A server by name, told apart from its namesakes. An id with no row left shows as itself. */
export function ServerLabel({ servers, id }: { servers: AgentServer[]; id: string | number }) {
    const server = servers.find((candidate) => String(candidate.id) === String(id));
    if (!server) return <span>#{id}</span>;
    return (
        <span className="inline-flex max-w-full min-w-0 items-center gap-1.5 align-middle" title={serverDetail(server)}>
            <ServerIcons server={server} />
            <span className="max-w-40 shrink-0 truncate">{server.name}</span>
            <span className="truncate text-[11px] text-muted-foreground">{serverDetail(server)}</span>
        </span>
    );
}
