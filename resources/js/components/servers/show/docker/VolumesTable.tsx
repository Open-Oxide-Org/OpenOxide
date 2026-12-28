import { useHttp } from '@inertiajs/react';
import { FileJson, FolderOpen, HardDrive, Loader2, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useMemo, useState } from 'react';
import { ClearFilters, ConfirmDialog, FilterMenu, HeaderCreate, ToolbarButton, ToolbarSearch } from '../../../ListKit';
import { cn } from '../../../../lib/utils';
import { formatBytes } from '../../../shared/serviceStats';
import { DataTable, PaginationFooter, RowAction, RowActions, Td, Th, Tr, usePagination } from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import { filesApi } from '../files/api';
import { CreateVolumeSheet } from './CreateVolumeSheet';
import type { DockerViewProps } from './DockerSection';
import { FilesPane } from './FilesPane';
import { InspectSheet, type InspectTarget } from './InspectSheet';
import { PruneDialog, type PruneRequest } from './PruneDialog';
import { scopedFilesApi } from './scopedFilesApi';
import {
    displayName,
    isHashName,
    matchesUsage,
    OwnerName,
    removalBlock,
    ResourceList,
    USAGE_FILTERS,
    type UsageFilter,
    UsedBy,
} from './resourceParts';
import type { DockerList, DockerVolume } from './types';
import { useDockerChanges } from './useDockerChanges';
import { BulkAction, BulkBar, useBulkRun, useSelection } from './bulk';

/** Sizes are slow to measure, so the list shows first and is read again once they are known. */
function useVolumeSizes(serverId: number, active: boolean, onMeasured: () => void) {
    const http = useHttp<Record<string, never>, unknown>({});

    const measure = useCallback(() => {
        // A failure leaves the sizes blank; the list itself is unaffected.
        const ignore = () => {};
        void http
            .get(`/servers/${serverId}/docker/usage`, {
                onSuccess: onMeasured,
                onHttpException: ignore,
                onNetworkError: ignore,
            })
            .catch(ignore);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [serverId, onMeasured]);

    useEffect(() => {
        if (active) measure();
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [active]);

    return { measure, measuring: http.processing };
}

function volumeDetail(volume: DockerVolume | undefined, id: string): string {
    const kind = isHashName(volume?.name ?? id) ? 'Anonymous volume' : 'Volume';
    return volume?.used_by.length ? `${kind} · Used by ${volume.used_by.join(', ')}` : kind;
}

export function VolumesTable({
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
    const { result, loading, reload } = useInspection<DockerList<DockerVolume>>(
        `/servers/${server.id}/docker/volumes`,
        active,
        { preload, revalidate: true },
    );
    const sizes = useVolumeSizes(server.id, active, reload);
    const changes = useDockerChanges(server.id, reload);
    const [search, setSearch] = useState('');
    const [usage, setUsage] = useState<UsageFilter>('all');
    const [creating, setCreating] = useState(false);
    const [doomed, setDoomed] = useState<DockerVolume | null>(null);
    const [prune, setPrune] = useState<PruneRequest | null>(null);
    const [inspected, setInspected] = useState<InspectTarget | null>(null);

    const volumes = result?.state === 'ready' ? result.report.items : [];
    const query = search.trim().toLowerCase();
    const browsed = volumes.find((volume) => volume.id === drilled);
    const mountpoint = browsed?.browsable ? browsed.mountpoint : null;
    const files = useMemo(
        () => (mountpoint ? scopedFilesApi(filesApi(`/servers/${server.id}/files`), mountpoint) : null),
        [server.id, mountpoint],
    );
    const rows = volumes
        .filter((volume) => matchesUsage(volume, usage) && volume.name.toLowerCase().includes(query))
        .sort((a, b) => a.name.localeCompare(b.name));
    const pagination = usePagination(rows, 'server-docker-volumes');
    const filtered = search !== '' || usage !== 'all';
    const selection = useSelection(rows, pagination.paged, (volume) => volume.id);
    const bulk = useBulkRun(server.id, () => {
        selection.clear();
        reload();
    });
    const [bulkAsking, setBulkAsking] = useState(false);
    const removable = selection.picked.filter(
        (volume) => removalBlock(volume) === null && volume.owner.kind !== 'service',
    );
    const names = new Map(volumes.map((volume) => [volume.id, volume.name]));

    const inspect = (volume: DockerVolume) =>
        setInspected({
            url: `/servers/${server.id}/docker/volumes/${encodeURIComponent(volume.id)}`,
            title: volume.name,
            subtitle: volume.mountpoint,
        });

    return (
        <>
            {drilled !== null && (
                <FilesPane
                    parent="Volumes"
                    name={browsed?.name ?? drilled}
                    titleSlot={titleSlot}
                    detail={volumeDetail(browsed, drilled)}
                    place="server"
                    api={files}
                    problem={
                        result === null || mountpoint
                            ? null
                            : result.state === 'unavailable'
                              ? result.reason
                              : 'This volume is not there or cannot be browsed.'
                    }
                    active={active}
                    onBack={onBack}
                />
            )}
            {/* Kept while drilled, so search and page are as they were left. */}
            <div className={cn('flex min-h-0 flex-1 flex-col gap-3', drilled !== null && 'hidden')}>
                {toolbar(
                    <>
                        <ToolbarSearch
                            value={search}
                            onChange={(value) => {
                                setSearch(value);
                                pagination.setPage(1);
                            }}
                            placeholder="Search volumes…"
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
                        aria-label="Remove unused volumes"
                        title="Remove unused volumes"
                        disabled={result?.state !== 'ready'}
                        onClick={() =>
                            setPrune({
                                resource: 'volumes',
                                title: 'Remove unused volumes',
                                description: `Their data on ${server.name} is deleted for good. Service volumes are always kept.`,
                                typeToConfirm: server.name,
                            })
                        }
                    />,
                )}
                {header({
                    loading,
                    onRefresh: () => {
                        reload();
                        sizes.measure();
                    },
                    primary: <HeaderCreate label="Create volume" onClick={() => setCreating(true)} />,
                })}

                <ResourceList
                    result={result}
                    shown={rows.length}
                    noun="volumes"
                    icon={HardDrive}
                    emptyHint="Volumes keep container data between restarts."
                >
                    <DataTable
                        storageKey="server-docker-volume-columns-select"
                        minWidth={956}
                        className="min-h-64"
                        head={
                            <>
                                {selection.head}
                                <Th>Name</Th>
                                <Th width={100} className="max-lg:hidden">
                                    Driver
                                </Th>
                                <Th width={100} align="right">
                                    Size
                                </Th>
                                <Th width={220}>Used by</Th>
                                <Th width={140} className="max-lg:hidden">
                                    Owner
                                </Th>
                                <Th className="max-[1500px]:hidden">Mountpoint</Th>
                                <Th width={140}>Actions</Th>
                            </>
                        }
                        footer={
                            <>
                                <BulkBar
                                    count={selection.picked.length}
                                    running={bulk.running}
                                    onClear={selection.clear}
                                >
                                    <BulkAction
                                        label="Remove"
                                        icon={<Trash2 />}
                                        eligible={removable.length}
                                        running={bulk.running}
                                        danger
                                        onClick={() => setBulkAsking(true)}
                                    />
                                </BulkBar>
                                <PaginationFooter pagination={pagination} noun="volume" />
                            </>
                        }
                    >
                        {pagination.paged.map((volume) => {
                            const blocked = removalBlock(volume);
                            return (
                                <Tr key={volume.id} onClick={() => inspect(volume)}>
                                    {selection.cell(volume, volume.name)}
                                    <Td mono>
                                        {volume.browsable ? (
                                            <button
                                                type="button"
                                                title={`Browse files of ${volume.name}`}
                                                className="cursor-pointer truncate text-left hover:underline"
                                                onClick={(event) => {
                                                    event.stopPropagation();
                                                    onDrill(volume.id);
                                                }}
                                            >
                                                {displayName(volume.name)}
                                            </button>
                                        ) : (
                                            <span className="truncate" title={volume.name}>
                                                {displayName(volume.name)}
                                            </span>
                                        )}
                                    </Td>
                                    <Td className="max-lg:hidden" muted>
                                        {volume.driver}
                                    </Td>
                                    <Td align="right" mono>
                                        {volume.size !== null ? (
                                            formatBytes(volume.size)
                                        ) : sizes.measuring ? (
                                            <Loader2 aria-label="Measuring" className="size-3.5 animate-spin" />
                                        ) : (
                                            '—'
                                        )}
                                    </Td>
                                    <Td>
                                        <UsedBy names={volume.used_by} />
                                    </Td>
                                    <Td className="max-lg:hidden">
                                        <OwnerName owner={volume.owner} />
                                    </Td>
                                    <Td className="max-[1500px]:hidden" mono muted>
                                        <span className="truncate" title={volume.mountpoint}>
                                            {volume.mountpoint}
                                        </span>
                                    </Td>
                                    <Td>
                                        <RowActions>
                                            <RowAction
                                                label={
                                                    volume.browsable
                                                        ? `Browse files of ${volume.name}`
                                                        : 'Only a plain local volume can be browsed'
                                                }
                                                disabled={!volume.browsable}
                                                onClick={() => onDrill(volume.id)}
                                            >
                                                <FolderOpen className="size-3.5" />
                                            </RowAction>
                                            <RowAction label={`Inspect ${volume.name}`} onClick={() => inspect(volume)}>
                                                <FileJson className="size-3.5" />
                                            </RowAction>
                                            <RowAction
                                                danger
                                                label={blocked ? `Remove: ${blocked}` : `Remove ${volume.name}`}
                                                disabled={blocked !== null || changes.processing || bulk.running}
                                                onClick={() => setDoomed(volume)}
                                            >
                                                {changes.pending === volume.id ? (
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

                <CreateVolumeSheet
                    open={creating}
                    serverId={server.id}
                    serverName={server.name}
                    onClose={() => setCreating(false)}
                    onCreated={reload}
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
                            removable.map((volume) => ['delete', `/volumes/${encodeURIComponent(volume.id)}`]),
                            selection.picked.length - removable.length,
                        )
                    }
                    title="Remove volumes"
                    confirmLabel="Remove"
                    typeToConfirm={server.name}
                    description={`Remove ${removable.length} of ${selection.picked.length} selected from ${server.name}? The rest are skipped.`}
                />
                <ConfirmDialog
                    open={doomed !== null}
                    onClose={() => setDoomed(null)}
                    onConfirm={() =>
                        doomed && changes.submit(doomed.id, 'delete', `/volumes/${encodeURIComponent(doomed.id)}`)
                    }
                    title="Remove volume"
                    confirmLabel="Remove"
                    typeToConfirm={doomed?.name}
                    description={
                        doomed
                            ? `Remove ${doomed.name} from ${server.name}? Its data is deleted and cannot be recovered.`
                            : ''
                    }
                />
            </div>
        </>
    );
}
