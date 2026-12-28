import { Link } from '@inertiajs/react';
import { ArrowUpRight, Layers, ListTree, Loader2, Network, Server, ServerOff } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { RowMenu, ToolbarSearch } from '../../../ListKit';
import { ServiceIcon } from '../../../shared/ServiceIcon';
import { buttonVariants } from '../../../ui/button';
import { DotLabel, type DotTone } from '../../../ui/dot-label';
import { DropdownMenuItem } from '../../../ui/dropdown';
import {
    CellIcon,
    CellTitle,
    DataTable,
    PaginationFooter,
    TableEmpty,
    Td,
    Th,
    Tr,
    usePagination,
} from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import type { DockerViewProps } from './DockerSection';
import { OwnerName } from './resourceParts';
import { SwarmServicePane } from './SwarmServicePane';
import type { SwarmOverview } from './types';

/** How many of the wanted replicas run, read from Docker's `2/3`. */
function replicaTone(replicas: string): DotTone {
    const [running, wanted] = replicas.split('/').map((part) => Number.parseInt(part, 10));
    if (!Number.isFinite(running) || !Number.isFinite(wanted) || wanted === 0) return 'muted';
    if (running >= wanted) return 'success';
    return running === 0 ? 'danger' : 'warning';
}

export function SwarmTab({
    server,
    active,
    preload,
    toolbar,
    header,
    titleSlot,
    drilled,
    onDrill,
    onBack,
}: DockerViewProps) {
    const { result, loading, reload } = useInspection<SwarmOverview>(`/servers/${server.id}/docker/swarm`, active, {
        preload,
        revalidate: true,
    });
    const [search, setSearch] = useState('');

    const overview = result?.state === 'ready' ? result.report : null;
    const services = overview?.services ?? [];
    const query = search.trim().toLowerCase();
    const rows = services
        .filter((service) =>
            `${service.name} ${service.image} ${service.mode} ${service.ports} ${
                service.owner.kind === 'service' ? service.owner.name : service.owner.kind
            }`
                .toLowerCase()
                .includes(query),
        )
        .sort((a, b) => a.name.localeCompare(b.name));
    const pagination = usePagination(rows, 'server-docker-swarm');
    const swarmHref = `/swarm?server=${server.id}`;
    const nodesLabel = overview?.is_manager ? `Manage nodes (${overview.nodes.length})` : 'Manage nodes';

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            {drilled !== null && (
                <SwarmServicePane
                    key={drilled}
                    serverId={server.id}
                    id={drilled}
                    service={services.find((service) => service.id === drilled)}
                    titleSlot={titleSlot}
                    onBack={onBack}
                />
            )}
            {/* Kept while drilled, so search and page are as they were left. */}
            <div className={cn('flex min-h-0 flex-1 flex-col gap-3', drilled !== null && 'hidden')}>
                {toolbar(
                    <ToolbarSearch
                        value={search}
                        onChange={(value) => {
                            setSearch(value);
                            pagination.setPage(1);
                        }}
                        placeholder="Search services…"
                    />,
                )}
                {header({
                    loading,
                    onRefresh: reload,
                    primary: (
                        <Link
                            href={swarmHref}
                            aria-label={nodesLabel}
                            title={nodesLabel}
                            className={buttonVariants({ variant: 'outline', size: 'icon' })}
                        >
                            <Network className="size-4" />
                        </Link>
                    ),
                })}

                {result === null ? (
                    <TableEmpty
                        className="appear-late flex-1"
                        icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                        title="Asking the server…"
                        hint="This can take a few seconds."
                    />
                ) : result.state === 'unavailable' ? (
                    <Empty icon={<ServerOff />} title="Swarm could not be read" hint={result.reason} />
                ) : !result.report.active ? (
                    <Empty
                        icon={<Layers />}
                        title="Swarm not initialized"
                        hint={`${server.name} is not part of a Swarm cluster.`}
                        link={{ href: swarmHref, label: 'Initialize Swarm' }}
                    />
                ) : !result.report.is_manager ? (
                    <Empty
                        icon={<Server />}
                        title="Worker node"
                        hint="Only a manager can list the cluster's services."
                        link={{ href: swarmHref, label: 'View the cluster' }}
                    />
                ) : rows.length === 0 ? (
                    <Empty
                        icon={<Layers />}
                        title={services.length === 0 ? 'No services' : 'No services match'}
                        hint={
                            services.length === 0 ? 'Nothing is running on this Swarm yet.' : 'Try a different search.'
                        }
                    />
                ) : (
                    <DataTable
                        storageKey="server-docker-swarm-columns"
                        minWidth={820}
                        className="min-h-64"
                        head={
                            <>
                                <Th first>Name</Th>
                                <Th width={140} className="max-lg:hidden">
                                    Owner
                                </Th>
                                <Th>Image</Th>
                                <Th width={120}>Mode</Th>
                                <Th width={100}>Replicas</Th>
                                <Th width={170} className="max-lg:hidden">
                                    Ports
                                </Th>
                                <Th width={90} align="right">
                                    Actions
                                </Th>
                            </>
                        }
                        footer={<PaginationFooter pagination={pagination} noun="service" />}
                    >
                        {pagination.paged.map((service) => (
                            <Tr key={service.id} onClick={() => onDrill(service.id)}>
                                <Td first mono>
                                    <CellTitle
                                        icon={
                                            <CellIcon>
                                                <ServiceIcon
                                                    service={{
                                                        kind: 'compose',
                                                        name:
                                                            service.owner.kind === 'service'
                                                                ? service.owner.name
                                                                : service.name,
                                                        image: service.image,
                                                    }}
                                                    className="size-4.5"
                                                    bundledOnly
                                                />
                                            </CellIcon>
                                        }
                                        title={<span title={service.name}>{service.name}</span>}
                                    />
                                </Td>
                                <Td className="max-lg:hidden">
                                    <OwnerName owner={service.owner} />
                                </Td>
                                <Td mono muted>
                                    <span className="truncate" title={service.image}>
                                        {service.image.split('@')[0]}
                                    </span>
                                </Td>
                                <Td>
                                    <DotLabel tone={service.mode.startsWith('global') ? 'info' : 'muted'}>
                                        {service.mode}
                                    </DotLabel>
                                </Td>
                                <Td>
                                    <DotLabel tone={replicaTone(service.replicas)}>{service.replicas}</DotLabel>
                                </Td>
                                <Td className="max-lg:hidden" mono muted>
                                    <span className="truncate" title={service.ports}>
                                        {service.ports || '—'}
                                    </span>
                                </Td>
                                <Td align="right">
                                    <RowMenu label={service.name}>
                                        <DropdownMenuItem onClick={() => onDrill(service.id)} className="gap-2 text-xs">
                                            <ListTree className="size-3.5" /> Tasks
                                        </DropdownMenuItem>
                                    </RowMenu>
                                </Td>
                            </Tr>
                        ))}
                    </DataTable>
                )}
            </div>
        </div>
    );
}

function Empty({
    icon,
    title,
    hint,
    link,
}: {
    icon: ReactNode;
    title: string;
    hint: string;
    link?: { href: string; label: string };
}) {
    return (
        <TableEmpty
            className="flex-1"
            icon={<span className="[&>svg]:size-8 [&>svg]:stroke-[1.5]">{icon}</span>}
            title={title}
            hint={hint}
            action={
                link && (
                    <Link href={link.href} className={buttonVariants({ variant: 'outline', size: 'sm' })}>
                        {link.label} <ArrowUpRight />
                    </Link>
                )
            }
        />
    );
}
