import { isStatusUnknown, type LiveContainer } from '../shared/liveContainers';
import { type StatusTone, statusToneFor } from '../services/serviceStatus';
import type { ServiceCardItem, ServiceCardServer } from './ServiceCard';

export interface ServiceSummary {
    status: string;
    tone: StatusTone;
    typeLabel: string;
    source: string;
    serverName: string | null;
}

export function summarizeService(
    service: ServiceCardItem,
    servers: ServiceCardServer[],
    containers: LiveContainer[] | null,
): ServiceSummary {
    const unknown =
        !service.has_active_deployment && isStatusUnknown(service.status, service.server_status, containers);
    const status = unknown ? 'unknown' : service.status.toLowerCase() || 'idle';
    const repo = service.repo_url?.replace(/^(\w+:\/\/[^/]+\/|[^/]+@[^:]+:)/, '').replace(/\.git$/, '');
    return {
        status,
        tone: statusToneFor(status),
        typeLabel: {
            app: 'Application',
            compose: 'Compose stack',
            database: service.db_kind || 'Database',
        }[service.kind],
        source: service.image || (repo && `${repo} · ${service.branch}`) || service.template_id || '',
        serverName:
            service.server_id === null
                ? null
                : (servers.find((s) => s.id === service.server_id)?.name ?? `Server ${service.server_id}`),
    };
}
