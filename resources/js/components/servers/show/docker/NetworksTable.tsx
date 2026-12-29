import { Box, FileJson, Loader2, Network, Plug, Trash2, Unplug } from 'lucide-react';
import { useState } from 'react';
import { ClearFilters, ConfirmDialog, FilterMenu, HeaderCreate, ToolbarButton, ToolbarSearch } from '../../../ListKit';
import { SheetField } from '../../../shared/SheetFields';
import { Button } from '../../../ui/button';
import { iconOption } from '../../../shared/OptionIcons';
import { SearchSelect } from '../../../ui/search-select';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../../ui/sheet';
import { DataTable, PaginationFooter, RowAction, RowActions, Td, Th, Tr, usePagination } from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import { CreateNetworkSheet } from './CreateNetworkSheet';
import type { DockerViewProps } from './DockerSection';
import { InspectSheet, type InspectTarget } from './InspectSheet';
import { PruneDialog, type PruneRequest } from './PruneDialog';
import {
    matchesUsage,
    OwnerName,
    removalBlock,
    ResourceList,
    USAGE_FILTERS,
    type UsageFilter,
    UsedBy,
} from './resourceParts';
import type { DockerContainer, DockerList, DockerNetwork } from './types';
import { useDockerChanges } from './useDockerChanges';
import { BulkAction, BulkBar, useBulkRun, useSelection } from './bulk';

export function NetworksTable({ server, active, preload, toolbar, header }: DockerViewProps) {
    const { result, loading, reload } = useInspection<DockerList<DockerNetwork>>(
        `/servers/${server.id}/docker/networks`,
        active,
        { preload, revalidate: true },
    );
    const changes = useDockerChanges(server.id, reload);
    const [search, setSearch] = useState('');
    const [usage, setUsage] = useState<UsageFilter>('all');
    const [creating, setCreating] = useState(false);
    const [connecting, setConnecting] = useState<string | null>(null);
    const [doomed, setDoomed] = useState<DockerNetwork | null>(null);
    const [prune, setPrune] = useState<PruneRequest | null>(null);
    const [inspected, setInspected] = useState<InspectTarget | null>(null);

    const networks = result?.state === 'ready' ? result.report.items : [];
    const query = search.trim().toLowerCase();
    const rows = networks
        .filter(
            (network) =>
                matchesUsage(network, usage) &&
                `${network.name} ${network.driver} ${network.subnets.join(' ')}`.toLowerCase().includes(query),
        )
        .sort((a, b) => a.name.localeCompare(b.name));
    const pagination = usePagination(rows, 'server-docker-networks');
    const filtered = search !== '' || usage !== 'all';
    const selection = useSelection(rows, pagination.paged, (network) => network.id);
    const bulk = useBulkRun(server.id, () => {
        selection.clear();
        reload();
    });
    const [bulkAsking, setBulkAsking] = useState(false);
    const removable = selection.picked.filter((network) => removalBlock(network) === null);
    const names = new Map(networks.map((network) => [network.id, network.name]));

    const inspect = (network: DockerNetwork) =>
        setInspected({
            url: `/servers/${server.id}/docker/networks/${encodeURIComponent(network.id)}`,
            title: network.name,
            subtitle: network.id,
        });

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            {toolbar(
                <>
                    <ToolbarSearch
                        value={search}
                        onChange={(value) => {
                            setSearch(value);
                            pagination.setPage(1);
                        }}
                        placeholder="Search networks…"
                    />
                    <FilterMenu
                        title="Usage"
                        value={usage}
                        options={USAGE_FILTERS}
                        onChange={(value) => {
                            setUsage(value);
                            pagination.setPage(1);
                        }}
                    />
                    {filtered && (
                        <ClearFilters
                            onClick={() => {
                                setSearch('');
                                setUsage('all');
                                pagination.setPage(1);
                            }}
                        />
                    )}
                </>,
                <ToolbarButton
                    icon={Trash2}
                    aria-label="Remove unused networks"
                    title="Remove unused networks"
                    disabled={result?.state !== 'ready'}
                    onClick={() =>
                        setPrune({
                            resource: 'networks',
                            title: 'Remove unused networks',
                            description: `Networks on ${server.name} with no containers. Docker's and OpenOxide's own are kept.`,
                        })
                    }
                />,
            )}
            {header({
                loading,
                onRefresh: () => {
                    selection.clear();
                    reload();
                },
                primary: <HeaderCreate label="Create network" onClick={() => setCreating(true)} />,
            })}

            <ResourceList
                result={result}
                shown={rows.length}
                noun="networks"
                icon={Network}
                emptyHint="Containers talk to each other over a network."
            >
                <DataTable
                    storageKey="server-docker-network-columns-select"
                    minWidth={936}
                    className="min-h-64"
                    head={
                        <>
                            {selection.head}
                            <Th>Name</Th>
                            <Th width={100}>Driver</Th>
                            <Th width={90} className="max-[1300px]:hidden">
                                Scope
                            </Th>
                            <Th width={170} className="max-lg:hidden">
                                Subnet
                            </Th>
                            <Th width={240}>Containers</Th>
                            <Th width={140} className="max-lg:hidden">
                                Owner
                            </Th>
                            <Th width={140}>Actions</Th>
                        </>
                    }
                    footer={
                        <>
                            <BulkBar count={selection.picked.length} running={bulk.running} onClear={selection.clear}>
                                <BulkAction
                                    label="Remove"
                                    icon={<Trash2 />}
                                    eligible={removable.length}
                                    running={bulk.running}
                                    danger
                                    onClick={() => setBulkAsking(true)}
                                />
                            </BulkBar>
                            <PaginationFooter pagination={pagination} noun="network" />
                        </>
                    }
                >
                    {pagination.paged.map((network) => {
                        const blocked = removalBlock(network);
                        return (
                            <Tr key={network.id} onClick={() => inspect(network)}>
                                {selection.cell(network, network.name)}
                                <Td mono>
                                    <span className="truncate" title={network.name}>
                                        {network.name}
                                    </span>
                                </Td>
                                <Td muted>{network.driver}</Td>
                                <Td className="max-[1300px]:hidden" muted>
                                    {network.scope}
                                </Td>
                                <Td className="max-lg:hidden" mono muted>
                                    <span className="truncate" title={network.subnets.join('\n')}>
                                        {network.subnets.join(', ') || '—'}
                                    </span>
                                </Td>
                                <Td>
                                    <UsedBy names={network.used_by} />
                                </Td>
                                <Td className="max-lg:hidden">
                                    <OwnerName owner={network.owner} />
                                </Td>
                                <Td>
                                    <RowActions>
                                        <RowAction
                                            label={`Containers on ${network.name}`}
                                            onClick={() => setConnecting(network.id)}
                                        >
                                            <Plug className="size-3.5" />
                                        </RowAction>
                                        <RowAction label={`Inspect ${network.name}`} onClick={() => inspect(network)}>
                                            <FileJson className="size-3.5" />
                                        </RowAction>
                                        <RowAction
                                            danger
                                            label={blocked ? `Remove: ${blocked}` : `Remove ${network.name}`}
                                            disabled={blocked !== null || changes.processing || bulk.running}
                                            onClick={() => setDoomed(network)}
                                        >
                                            {changes.pending === network.id ? (
                                                <Loader2 className="size-3.5 animate-spin" />
                                            ) : (
                                                <Trash2 className="size-3.5" />
                                            )}
                                        </RowAction>
                                    </RowActions>
                                </Td>
                            </Tr>
                        );
                    })}
                </DataTable>
            </ResourceList>

            <CreateNetworkSheet
                open={creating}
                serverId={server.id}
                serverName={server.name}
                onClose={() => setCreating(false)}
                onCreated={reload}
            />
            <ConnectionsSheet
                serverId={server.id}
                network={networks.find((network) => network.id === connecting) ?? null}
                changes={changes}
                onClose={() => setConnecting(null)}
            />
            <PruneDialog
                serverId={server.id}
                request={prune}
                names={names}
                onClose={() => setPrune(null)}
                onPruned={reload}
            />
            <InspectSheet target={inspected} onClose={() => setInspected(null)} />
            <ConfirmDialog
                open={bulkAsking}
                onClose={() => setBulkAsking(false)}
                onConfirm={() =>
                    void bulk.run(
                        'removed',
                        removable.map((network) => ['delete', `/networks/${encodeURIComponent(network.id)}`]),
                        selection.picked.length - removable.length,
                    )
                }
                title="Remove networks"
                confirmLabel="Remove"
                description={`Remove ${removable.length} of ${selection.picked.length} selected from ${server.name}? The rest are skipped.`}
            />
            <ConfirmDialog
                open={doomed !== null}
                onClose={() => setDoomed(null)}
                onConfirm={() =>
                    doomed && changes.submit(doomed.id, 'delete', `/networks/${encodeURIComponent(doomed.id)}`)
                }
                title="Remove network"
                confirmLabel="Remove"
                description={doomed ? `Remove ${doomed.name} from ${server.name}?` : ''}
            />
        </div>
    );
}

type Changes = ReturnType<typeof useDockerChanges>;

function ConnectionsSheet({
    serverId,
    network,
    changes,
    onClose,
}: {
    serverId: number;
    network: DockerNetwork | null;
    changes: Changes;
    onClose: () => void;
}) {
    // The last network stays so the content survives the slide-out.
    const [shown, setShown] = useState(network);
    if (network && network !== shown) setShown(network);

    return (
        <Sheet open={network !== null} onOpenChange={(open) => !open && onClose()}>
            <SheetContent
                side="right"
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                {shown && (
                    <>
                        <SheetHeader>
                            <SheetTitle className="truncate pr-8">{shown.name}</SheetTitle>
                            <SheetDescription>Containers connected to this network.</SheetDescription>
                        </SheetHeader>
                        <Connections key={shown.id} serverId={serverId} network={shown} changes={changes} />
                    </>
                )}
            </SheetContent>
        </Sheet>
    );
}

function Connections({ serverId, network, changes }: { serverId: number; network: DockerNetwork; changes: Changes }) {
    const { result } = useInspection<DockerList<DockerContainer>>(`/servers/${serverId}/docker/containers`, true);
    const [chosen, setChosen] = useState('');
    const [leaving, setLeaving] = useState<string | null>(null);
    const containers = result?.state === 'ready' ? result.report.items : [];
    const options = containers
        .filter((container) => !network.used_by.includes(container.name))
        .map((container) => iconOption(container.id, container.name, Box));
    const path = `/networks/${encodeURIComponent(network.id)}/connections`;

    const connect = () => {
        changes.submit(network.id, 'post', path, { container: chosen });
        setChosen('');
    };

    const disconnect = (name: string) => {
        const id = containers.find((container) => container.name === name)?.id ?? name;
        changes.submit(network.id, 'delete', `${path}/${encodeURIComponent(id)}`);
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6">
            <SheetField label="Connect a container" error={result?.state === 'unavailable' ? result.reason : undefined}>
                <div className="flex items-center gap-2">
                    <SearchSelect
                        aria-label="Container"
                        className="min-w-0 flex-1"
                        searchable
                        placeholder={result === null ? 'Asking the server…' : 'Choose a container'}
                        value={chosen}
                        options={options}
                        onValueChange={setChosen}
                    />
                    <Button
                        type="button"
                        size="icon"
                        aria-label="Connect container"
                        title="Connect container"
                        disabled={!chosen || changes.processing}
                        onClick={connect}
                    >
                        {changes.processing ? <Loader2 className="animate-spin" /> : <Plug />}
                    </Button>
                </div>
            </SheetField>
            {network.used_by.length === 0 ? (
                <p className="text-xs text-muted-foreground">No containers are connected.</p>
            ) : (
                <ul className="divide-y divide-border/60 rounded-lg border border-border/70">
                    {network.used_by.map((name) => (
                        <li key={name} className="flex items-center gap-3 py-1.5 pr-2 pl-3">
                            <span className="min-w-0 flex-1 truncate font-mono text-xs" title={name}>
                                {name}
                            </span>
                            <RowAction
                                danger
                                label={network.locked ? `Disconnect: ${network.locked}` : `Disconnect ${name}`}
                                disabled={network.locked !== null || changes.processing}
                                onClick={() => setLeaving(name)}
                            >
                                <Unplug className="size-3.5" />
                            </RowAction>
                        </li>
                    ))}
                </ul>
            )}
            <ConfirmDialog
                open={leaving !== null}
                onClose={() => setLeaving(null)}
                onConfirm={() => leaving && disconnect(leaving)}
                title="Disconnect container"
                confirmLabel="Disconnect"
                description={leaving ? `Disconnect ${leaving} from ${network.name}?` : ''}
            />
        </div>
    );
}
