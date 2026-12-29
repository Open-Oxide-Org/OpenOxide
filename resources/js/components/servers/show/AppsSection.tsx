import { router } from '@inertiajs/react';
import { AppWindow, Database, Layers, Package } from 'lucide-react';
import { useState } from 'react';
import { ClearFilters, FilterMenu, Toolbar, ToolbarSearch } from '../../ListKit';
import { allOption, dotOption, iconOption } from '../../shared/OptionIcons';
import { ServiceIcon } from '../../shared/ServiceIcon';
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

type Kind = ServerApplication['kind'];
type Status = ServerApplication['status'];

const KINDS: Record<Kind, { label: string; icon: typeof AppWindow }> = {
    app: { label: 'App', icon: AppWindow },
    compose: { label: 'Compose', icon: Layers },
    database: { label: 'Database', icon: Database },
};

function KindIcon({ kind }: { kind: Kind }) {
    const Icon = KINDS[kind].icon;
    return <Icon aria-hidden className="size-3.5 shrink-0" />;
}

const KIND_FILTERS = [
    allOption<'all' | Kind>('all', 'All types'),
    iconOption<'all' | Kind>('app', KINDS.app.label, KINDS.app.icon),
    iconOption<'all' | Kind>('compose', KINDS.compose.label, KINDS.compose.icon),
    iconOption<'all' | Kind>('database', KINDS.database.label, KINDS.database.icon),
];

const STATUS_FILTERS = [
    allOption<'all' | Status>('all', 'All statuses'),
    { ...dotOption('running', 'Running', 'success'), value: 'running' as const },
    { ...dotOption('building', 'Building', 'warning'), value: 'building' as const },
    { ...dotOption('failed', 'Failed', 'danger'), value: 'failed' as const },
    { ...dotOption('stopped', 'Stopped', 'danger'), value: 'stopped' as const },
    { ...dotOption('idle', 'Idle', 'muted'), value: 'idle' as const },
];

export function AppsSection({ applications }: { applications: ServerApplication[] }) {
    const [search, setSearch] = useState('');
    const [kind, setKind] = useState<'all' | Kind>('all');
    const [status, setStatus] = useState<'all' | Status>('all');
    const query = search.trim().toLowerCase();
    const rows = applications.filter(
        (app) =>
            (kind === 'all' || app.kind === kind) &&
            (status === 'all' || app.status === status) &&
            `${app.name} ${app.project_name ?? ''} ${app.domain ?? ''} ${app.image ?? ''}`
                .toLowerCase()
                .includes(query),
    );
    const pagination = usePagination(rows, 'server-services');
    const filtered = search !== '' || kind !== 'all' || status !== 'all';

    const resetPage = <T,>(set: (value: T) => void) => {
        return (value: T) => {
            set(value);
            pagination.setPage(1);
        };
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            <Toolbar>
                <ToolbarSearch value={search} onChange={resetPage(setSearch)} placeholder="Search services…" />
                <FilterMenu title="Type" value={kind} options={KIND_FILTERS} onChange={resetPage(setKind)} />
                <FilterMenu title="Status" value={status} options={STATUS_FILTERS} onChange={resetPage(setStatus)} />
                {filtered && (
                    <ClearFilters
                        onClick={() => {
                            setSearch('');
                            setKind('all');
                            setStatus('all');
                            pagination.setPage(1);
                        }}
                    />
                )}
            </Toolbar>
            {rows.length === 0 ? (
                <TableEmpty
                    icon={<Package className="size-8" strokeWidth={1.5} />}
                    title={applications.length === 0 ? 'Nothing deployed here yet' : 'No services match'}
                    hint={
                        applications.length === 0
                            ? 'Services you deploy to this server appear here.'
                            : 'Try a different search or filter.'
                    }
                />
            ) : (
                <DataTable
                    storageKey="server-services"
                    className="min-h-64"
                    head={
                        <>
                            <Th first>Service</Th>
                            <Th width={130}>Type</Th>
                            <Th width={140}>Status</Th>
                            <Th width={180} className="max-lg:hidden">
                                Project
                            </Th>
                            <Th className="max-xl:hidden">Domain</Th>
                        </>
                    }
                    footer={<PaginationFooter pagination={pagination} noun="service" />}
                >
                    {pagination.paged.map((app) => (
                        <Tr key={app.id} onClick={() => router.visit(`/services/${app.id}`)}>
                            <Td first>
                                <CellTitle
                                    icon={
                                        <CellIcon>
                                            <ServiceIcon
                                                service={{ kind: app.kind, name: app.name, image: app.image }}
                                                className="size-4.5"
                                            />
                                        </CellIcon>
                                    }
                                    title={app.name}
                                    subtitle={app.image ?? undefined}
                                    mono
                                />
                            </Td>
                            <Td muted>
                                <KindIcon kind={app.kind} />
                                <span className="truncate">{KINDS[app.kind].label}</span>
                            </Td>
                            <Td>
                                <StateDot state={app.status} />
                            </Td>
                            <Td className="max-lg:hidden" muted>
                                {app.project_name ?? '—'}
                            </Td>
                            <Td className="max-xl:hidden" mono muted>
                                {app.domain ?? '—'}
                            </Td>
                        </Tr>
                    ))}
                </DataTable>
            )}
        </div>
    );
}
