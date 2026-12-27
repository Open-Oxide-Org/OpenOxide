import { router } from '@inertiajs/react';
import { Boxes, Loader2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { ClearFilters, FilterMenu, Toolbar, ToolbarSearch } from '../../ListKit';
import { formatUptime, useNow } from '../../services/containerStates';
import type { LiveContainer } from '../../shared/liveContainers';
import { allOption, dotOption } from '../../shared/OptionIcons';
import { ServiceIcon, type ServiceIconSource } from '../../shared/ServiceIcon';
import { formatContainerMemory, formatCpu } from '../../shared/serviceStats';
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
} from '../../ui/table';
import { type ServerApplication, StateDot } from '../ServerSections';

type StateFilter = 'all' | 'running' | 'stopped';

const STATE_FILTERS = [
    allOption<StateFilter>('all', 'All states'),
    { ...dotOption('running', 'Running', 'success'), value: 'running' as const },
    { ...dotOption('stopped', 'Not running', 'danger'), value: 'stopped' as const },
];

/** A stack's members are told apart by their compose service; a single-image app by its image. */
export function iconSource(container: LiveContainer, app?: ServerApplication): ServiceIconSource {
    return {
        kind: app?.kind ?? 'compose',
        name: container.service ?? app?.name ?? container.name,
        image: app && app.kind !== 'compose' ? app.image : null,
    };
}

const HEALTH = {
    starting: { dot: 'restarting', label: 'Starting' },
    healthy: { dot: 'running', label: 'Healthy' },
    unhealthy: { dot: 'failed', label: 'Unhealthy' },
} as const;

function ContainerHealth({ container }: { container: LiveContainer }) {
    if (!container.health) return <span className="text-muted-foreground">—</span>;
    const health = HEALTH[container.health];
    return <StateDot state={health.dot} label={health.label} />;
}

function Uptime({ container }: { container: LiveContainer }) {
    const now = useNow();
    const startedAt = container.started_at ? Date.parse(container.started_at) : Number.NaN;
    if (container.state !== 'running' || Number.isNaN(startedAt)) return '—';
    return <span title={new Date(startedAt).toLocaleString()}>{formatUptime(now - startedAt)}</span>;
}

export function ContainersSection({
    containers,
    applications,
}: {
    containers: LiveContainer[] | null;
    applications: ServerApplication[];
}) {
    const [search, setSearch] = useState('');
    const [state, setState] = useState<StateFilter>('all');
    const query = search.trim().toLowerCase();
    const apps = useMemo(() => new Map(applications.map((app) => [app.id, app])), [applications]);
    const rows = (containers ?? [])
        .filter(
            (c) =>
                (state === 'all' || (state === 'running') === (c.state === 'running')) &&
                `${c.name} ${c.service ?? ''} ${apps.get(c.service_id)?.name ?? ''} ${apps.get(c.service_id)?.image ?? ''}`
                    .toLowerCase()
                    .includes(query),
        )
        // Ordered by name so rows hold still while live figures change.
        .sort((a, b) => a.name.localeCompare(b.name));
    const pagination = usePagination(rows, 'server-containers');
    const filtered = search !== '' || state !== 'all';

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            <Toolbar>
                <ToolbarSearch
                    value={search}
                    onChange={(value) => {
                        setSearch(value);
                        pagination.setPage(1);
                    }}
                    placeholder="Search containers…"
                />
                <FilterMenu
                    title="State"
                    value={state}
                    options={STATE_FILTERS}
                    onChange={(value) => {
                        setState(value);
                        pagination.setPage(1);
                    }}
                />
                {filtered && (
                    <ClearFilters
                        onClick={() => {
                            setSearch('');
                            setState('all');
                            pagination.setPage(1);
                        }}
                    />
                )}
            </Toolbar>
            {containers === null ? (
                <TableEmpty
                    icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                    title="Reading containers…"
                    hint="If this does not clear, the server is not reachable right now."
                />
            ) : rows.length === 0 ? (
                <TableEmpty
                    icon={<Boxes className="size-8" strokeWidth={1.5} />}
                    title={containers.length === 0 ? 'No containers' : 'No containers match'}
                    hint={
                        containers.length === 0
                            ? 'OpenOxide containers on this server appear here.'
                            : 'Try a different search or filter.'
                    }
                />
            ) : (
                <DataTable
                    storageKey="server-container-columns"
                    minWidth={820}
                    className="min-h-64"
                    head={
                        <>
                            <Th first>Container</Th>
                            <Th width={120}>State</Th>
                            <Th width={120}>Health</Th>
                            <Th width={100} align="right">
                                Restarts
                            </Th>
                            <Th width={120} className="max-[1400px]:hidden">
                                Uptime
                            </Th>
                            <Th width={90} align="right">
                                CPU
                            </Th>
                            <Th width={160} align="right">
                                Memory
                            </Th>
                            <Th className="max-[1700px]:hidden">Image</Th>
                            <Th width={150} className="max-lg:hidden">
                                Service
                            </Th>
                        </>
                    }
                    footer={<PaginationFooter pagination={pagination} noun="container" />}
                >
                    {pagination.paged.map((c) => {
                        const app = apps.get(c.service_id);
                        const source = iconSource(c, app);
                        return (
                            <Tr
                                key={c.name}
                                onClick={c.service_id ? () => router.visit(`/services/${c.service_id}`) : undefined}
                            >
                                <Td first>
                                    <CellTitle
                                        icon={
                                            <CellIcon>
                                                <ServiceIcon service={source} className="size-4.5" />
                                            </CellIcon>
                                        }
                                        title={<span title={c.name}>{c.name}</span>}
                                        subtitle={c.service ?? undefined}
                                        mono
                                    />
                                </Td>
                                <Td>
                                    <StateDot state={c.state} />
                                </Td>
                                <Td>
                                    <ContainerHealth container={c} />
                                </Td>
                                <Td align="right" mono muted>
                                    {c.restart_count ?? '—'}
                                </Td>
                                <Td className="max-[1400px]:hidden" mono muted>
                                    <Uptime container={c} />
                                </Td>
                                <Td align="right" mono>
                                    {c.cpu_percent === null ? '—' : formatCpu(c.cpu_percent)}
                                </Td>
                                <Td align="right" mono>
                                    {c.mem_used === null ? '—' : formatContainerMemory(c.mem_used, c.mem_limit)}
                                </Td>
                                <Td className="max-[1700px]:hidden" mono muted>
                                    {source.image ?? '—'}
                                </Td>
                                <Td className="max-lg:hidden" muted>
                                    {app?.name ?? '—'}
                                </Td>
                            </Tr>
                        );
                    })}
                </DataTable>
            )}
        </div>
    );
}
