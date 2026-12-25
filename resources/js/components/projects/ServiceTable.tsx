import { Link, router } from '@inertiajs/react';
import { Box } from 'lucide-react';
import { formatWhen, fullDate } from '../../lib/deployment-format';
import { DotLabel, type DotTone } from '../servers/swarmShared';
import type { StatusTone } from '../services/serviceStatus';
import type { LiveContainer } from '../shared/liveContainers';
import { ServerRef } from '../shared/ResourceIcons';
import { ServiceIcon } from '../shared/ServiceIcon';
import { Checkbox } from '../ui/checkbox';
import { CellTitle, DataTable, PaginationFooter, Td, Th, Tr, usePagination } from '../ui/table';
import type { ServiceCardItem, ServiceCardServer } from './ServiceCard';
import { summarizeService } from './serviceSummary';

const DOT_TONES: Record<StatusTone, DotTone> = { ok: 'success', busy: 'warning', off: 'muted', bad: 'danger' };

export function ServiceTable<T extends ServiceCardItem>({
    services,
    servers,
    containersFor,
    selectedIds,
    onSelectionChange,
}: {
    services: T[];
    servers: ServiceCardServer[];
    containersFor: (service: T) => LiveContainer[] | null;
    selectedIds: number[];
    onSelectionChange: (ids: number[]) => void;
}) {
    const pagination = usePagination(services, 'project-services');
    const pageIds = pagination.paged.map((service) => service.id);
    const selectedOnPage = pageIds.filter((id) => selectedIds.includes(id)).length;
    const select = (ids: number[], on: boolean) => {
        const others = selectedIds.filter((id) => !ids.includes(id));
        onSelectionChange(on ? [...others, ...ids] : others);
    };

    return (
        <DataTable
            storageKey="project-services"
            minWidth={0}
            footer={<PaginationFooter pagination={pagination} noun="service" />}
            head={
                <>
                    <Th first width={56} minWidth={56}>
                        <Checkbox
                            aria-label="Select all services on this page"
                            checked={selectedOnPage === pageIds.length}
                            indeterminate={selectedOnPage > 0 && selectedOnPage < pageIds.length}
                            onCheckedChange={(on) => select(pageIds, on)}
                        />
                    </Th>
                    <Th>Service</Th>
                    <Th className="max-md:hidden" icon={<Box aria-hidden className="size-3.5 shrink-0" />}>
                        Type / Image
                    </Th>
                    <Th width={180} className="max-lg:hidden">
                        Server
                    </Th>
                    <Th width={130}>Status</Th>
                    <Th width={150} align="right" className="max-sm:hidden">
                        Updated
                    </Th>
                </>
            }
        >
            {pagination.paged.map((service) => {
                const summary = summarizeService(service, servers, containersFor(service));
                const selected = selectedIds.includes(service.id);
                const updated = service.updated_at ?? service.created_at;
                return (
                    <Tr
                        key={service.id}
                        testId="service-row"
                        selected={selected}
                        onClick={() => router.visit(`/services/${service.id}`)}
                    >
                        <Td first>
                            <span className="inline-flex" onClick={(e) => e.stopPropagation()}>
                                <Checkbox
                                    aria-label={`Select ${service.name}`}
                                    checked={selected}
                                    onCheckedChange={(on) => select([service.id], on)}
                                />
                            </span>
                        </Td>
                        <Td>
                            <CellTitle
                                icon={<ServiceIcon service={service} className="size-4 shrink-0" />}
                                title={
                                    <Link href={`/services/${service.id}`} onClick={(e) => e.stopPropagation()}>
                                        {service.name}
                                    </Link>
                                }
                            />
                        </Td>
                        <Td className="max-md:hidden">
                            <CellTitle
                                title={<span className="capitalize">{summary.typeLabel}</span>}
                                subtitle={summary.source || undefined}
                                mono
                            />
                        </Td>
                        <Td muted className="max-lg:hidden">
                            <ServerRef server={servers.find((s) => s.id === service.server_id)} fallback="Unassigned">
                                {summary.serverName}
                            </ServerRef>
                        </Td>
                        <Td>
                            <DotLabel tone={DOT_TONES[summary.tone]} className="capitalize">
                                {summary.status}
                            </DotLabel>
                        </Td>
                        <Td muted align="right" className="max-sm:hidden">
                            <span title={fullDate(updated)}>{formatWhen(updated)}</span>
                        </Td>
                    </Tr>
                );
            })}
        </DataTable>
    );
}
