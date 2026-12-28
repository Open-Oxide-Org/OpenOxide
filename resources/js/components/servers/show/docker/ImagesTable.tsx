import { Download, Eraser, FileJson, Layers, Loader2, Trash2 } from 'lucide-react';
import { useState } from 'react';
import { formatWhen, fullDate } from '../../../../lib/deployment-format';
import { ClearFilters, ConfirmDialog, FilterMenu, ToolbarButton, ToolbarSearch } from '../../../ListKit';
import { formatBytes } from '../../../shared/serviceStats';
import { Button } from '../../../ui/button';
import { ServiceIcon } from '../../../shared/ServiceIcon';
import {
    CellIcon,
    CellTitle,
    DataTable,
    PaginationFooter,
    RowAction,
    RowActions,
    Td,
    Th,
    Tr,
    usePagination,
} from '../../../ui/table';
import { useInspection } from '../../ServerSections';
import type { DockerViewProps } from './DockerSection';
import { InspectSheet, type InspectTarget } from './InspectSheet';
import { PruneDialog, type PruneRequest } from './PruneDialog';
import { PullImageSheet } from './PullImageSheet';
import {
    matchesUsage,
    OwnerName,
    removalBlock,
    ResourceList,
    shortId,
    USAGE_FILTERS,
    type UsageFilter,
    UsedBy,
} from './resourceParts';
import type { DockerImage, DockerList, ImagePlatform } from './types';
import { useDockerChanges } from './useDockerChanges';
import { BulkAction, BulkBar, useBulkRun, useSelection } from './bulk';

/** One row per tag, as each is removed on its own. */
interface ImageRow {
    key: string;
    image: DockerImage;
    tag: string | null;
}

export function ImagesTable({ server, active, preload, toolbar, header }: DockerViewProps) {
    const { result, loading, reload } = useInspection<DockerList<DockerImage>>(
        `/servers/${server.id}/docker/images`,
        active,
        { preload, revalidate: true },
    );
    const changes = useDockerChanges(server.id, reload);
    // Apart from the other changes: a pull can take many minutes and must not block them.
    const pulls = useDockerChanges(server.id, reload);
    const [search, setSearch] = useState('');
    const [usage, setUsage] = useState<UsageFilter>('all');
    const [pulling, setPulling] = useState(false);
    const [doomed, setDoomed] = useState<ImageRow | null>(null);
    const [prune, setPrune] = useState<PruneRequest | null>(null);
    const [inspected, setInspected] = useState<InspectTarget | null>(null);

    const images = result?.state === 'ready' ? result.report.items : [];
    const query = search.trim().toLowerCase();
    const rows: ImageRow[] = images
        .filter((image) => matchesUsage(image, usage))
        .flatMap((image) =>
            (image.tags.length > 0 ? image.tags : [null]).map((tag) => ({ key: `${image.id} ${tag}`, image, tag })),
        )
        .filter((row) => `${row.tag ?? '<none>'} ${shortId(row.image.id)}`.toLowerCase().includes(query))
        .sort((a, b) => (a.tag ?? '\uffff').localeCompare(b.tag ?? '\uffff'));
    const pagination = usePagination(rows, 'server-docker-images');
    const filtered = search !== '' || usage !== 'all';
    const selection = useSelection(rows, pagination.paged, (row) => row.key);
    const bulk = useBulkRun(server.id, () => {
        selection.clear();
        reload();
    });
    const [bulkAsking, setBulkAsking] = useState(false);
    const removable = selection.picked.filter((row) => removalBlock(row.image) === null);
    const names = new Map(images.map((image) => [image.id, image.tags[0] ?? shortId(image.id)]));

    const pull = (reference: string, platform: ImagePlatform) =>
        pulls.submit(reference, 'post', '/images', {
            reference,
            platform: platform === 'default' ? undefined : platform,
        });

    const remove = ({ image, tag }: ImageRow) => {
        const reference = tag ? `?${new URLSearchParams({ reference: tag })}` : '';
        changes.submit(image.id, 'delete', `/images/${encodeURIComponent(image.id)}${reference}`);
    };

    const inspect = ({ image, tag }: ImageRow) =>
        setInspected({
            url: `/servers/${server.id}/docker/images/${encodeURIComponent(image.id)}`,
            title: tag ?? shortId(image.id),
            subtitle: image.id,
        });

    const pruneDangling = () => {
        const dangling = new Set(images.filter((image) => image.tags.length === 0).map((image) => image.id));
        setPrune({
            resource: 'images',
            title: 'Remove dangling images',
            description: `Untagged images on ${server.name} that no container uses.`,
            only: (id) => dangling.has(id),
        });
    };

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
                        placeholder="Search images…"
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
                <>
                    <ToolbarButton
                        icon={Eraser}
                        aria-label="Remove dangling images"
                        title="Remove dangling images"
                        disabled={result?.state !== 'ready'}
                        onClick={pruneDangling}
                    />
                    <ToolbarButton
                        icon={Trash2}
                        aria-label="Remove unused images"
                        title="Remove unused images"
                        disabled={result?.state !== 'ready'}
                        onClick={() =>
                            setPrune({
                                resource: 'images',
                                title: 'Remove unused images',
                                description: `Every image on ${server.name} that no container uses, tagged or not.`,
                            })
                        }
                    />
                </>,
            )}
            {header({
                loading,
                onRefresh: () => {
                    selection.clear();
                    reload();
                },
                primary: (
                    <Button
                        type="button"
                        className="h-9 gap-1.5"
                        aria-label="Pull image"
                        title="Pull image"
                        disabled={pulls.processing}
                        onClick={() => setPulling(true)}
                    >
                        <Download className="size-3.5" />
                        Pull
                    </Button>
                ),
            })}

            {pulls.pending && (
                <p role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
                    <Loader2 className="size-3.5 animate-spin" />
                    <span className="truncate">
                        Pulling <span className="font-mono text-foreground">{pulls.pending}</span>…
                    </span>
                </p>
            )}

            <ResourceList
                result={result}
                shown={rows.length}
                noun="images"
                icon={Layers}
                emptyHint="Pull one, or deploy a service."
            >
                <DataTable
                    storageKey="server-docker-image-columns-select"
                    minWidth={876}
                    className="min-h-64"
                    head={
                        <>
                            {selection.head}
                            <Th>Repository:Tag</Th>
                            <Th width={130} className="max-lg:hidden">
                                ID
                            </Th>
                            <Th width={100} align="right">
                                Size
                            </Th>
                            <Th width={110} className="max-[1300px]:hidden">
                                Created
                            </Th>
                            <Th width={220}>Used by</Th>
                            <Th width={140} className="max-lg:hidden">
                                Owner
                            </Th>
                            <Th width={110}>Actions</Th>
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
                            <PaginationFooter pagination={pagination} noun="image" />
                        </>
                    }
                >
                    {pagination.paged.map((row) => {
                        const { image, tag } = row;
                        const name = tag ?? shortId(image.id);
                        const blocked = removalBlock(image);
                        return (
                            <Tr key={row.key} onClick={() => inspect(row)}>
                                {selection.cell(row, row.tag ?? shortId(row.image.id))}
                                <Td mono>
                                    <CellTitle
                                        icon={
                                            <CellIcon>
                                                <ServiceIcon
                                                    service={{ kind: 'compose', image: tag }}
                                                    className="size-4.5"
                                                    bundledOnly
                                                />
                                            </CellIcon>
                                        }
                                        title={<span title={tag ?? 'Untagged'}>{tag ?? '<none>'}</span>}
                                    />
                                </Td>
                                <Td className="max-lg:hidden" mono muted>
                                    {shortId(image.id)}
                                </Td>
                                <Td align="right" mono>
                                    {formatBytes(image.size)}
                                </Td>
                                <Td className="max-[1300px]:hidden" muted>
                                    <span title={image.created_at ? fullDate(image.created_at) : undefined}>
                                        {formatWhen(image.created_at)}
                                    </span>
                                </Td>
                                <Td>
                                    <UsedBy names={image.used_by} />
                                </Td>
                                <Td className="max-lg:hidden">
                                    <OwnerName owner={image.owner} />
                                </Td>
                                <Td>
                                    <RowActions>
                                        <RowAction label={`Inspect ${name}`} onClick={() => inspect(row)}>
                                            <FileJson className="size-3.5" />
                                        </RowAction>
                                        <RowAction
                                            danger
                                            label={blocked ? `Remove: ${blocked}` : `Remove ${name}`}
                                            disabled={blocked !== null || changes.processing || bulk.running}
                                            onClick={() => setDoomed(row)}
                                        >
                                            {changes.pending === image.id ? (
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

            <PullImageSheet open={pulling} serverName={server.name} onClose={() => setPulling(false)} onPull={pull} />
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
                        removable.map((row) => [
                            'delete',
                            `/images/${encodeURIComponent(row.image.id)}${row.tag ? `?${new URLSearchParams({ reference: row.tag })}` : ''}`,
                        ]),
                        selection.picked.length - removable.length,
                    )
                }
                title="Remove images"
                confirmLabel="Remove"
                description={`Remove ${removable.length} of ${selection.picked.length} selected from ${server.name}? The rest are skipped.`}
            />
            <ConfirmDialog
                open={doomed !== null}
                onClose={() => setDoomed(null)}
                onConfirm={() => doomed && remove(doomed)}
                title="Remove image"
                confirmLabel="Remove"
                description={doomed ? `Remove ${doomed.tag ?? shortId(doomed.image.id)} from ${server.name}?` : ''}
            />
        </div>
    );
}
