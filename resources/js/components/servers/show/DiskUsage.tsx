import {
    ArrowUp,
    ChevronRight,
    Copy,
    FolderOpen,
    HardDrive,
    Link2,
    Loader2,
    RefreshCw,
    Square,
    TriangleAlert,
} from 'lucide-react';
import { Fragment, type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { ConfirmDialog } from '../../ListKit';
import { ActionButton } from '../../services/studio/RowActions';
import { GaugeRing, textTone } from '../../shared/GaugeRing';
import { formatBytes, formatMemoryPair } from '../../shared/serviceStats';
import { Button } from '../../ui/button';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuTrigger,
} from '../../ui/dropdown';
import { TableEmpty } from '../../ui/table';
import { Tooltip } from '../../ui/tooltip';
import { deleteBlock, withoutDeleted } from './diskDelete';
import { FileRequestError, filesApi, joinPath, parentPath, send } from './files/api';
import { DeleteItem } from './files/EntryMenu';
import type { MenuAnchor } from './files/EntryViews';
import { EntryIcon } from './files/glyphs';
import { PathTrail } from './files/PathBar';

interface Mount {
    path: string;
    device: string;
    filesystem: string;
    size: number;
    used: number;
    available: number;
    inodes: { total: number; used: number } | null;
}

interface UsageEntry {
    name: string;
    kind: 'directory' | 'file' | 'symlink';
    size: number;
}

interface FolderUsage {
    path: string;
    total: number | null;
    entries: UsageEntry[];
    truncated: boolean;
}

/** Percent used as `df` counts it: of what an unprivileged process could ever fill. */
const percent = (used: number, available: number) =>
    used + available > 0 ? Math.ceil((used / (used + available)) * 100) : 0;

const share = (size: number, total: number) => (total > 0 ? Math.min((size / total) * 100, 100) : 0);

/** The mount a folder lives on: the deepest one above it. */
const mountOf = (path: string, mounts: Mount[]) =>
    mounts
        .filter((mount) => mount.path === '/' || path === mount.path || path.startsWith(`${mount.path}/`))
        .toSorted((a, b) => b.path.length - a.path.length)
        .at(0);

const inodePercent = ({ inodes }: Mount) => (inodes ? Math.ceil(share(inodes.used, inodes.total)) : 0);

const formatShare = (value: number) =>
    value === 0 ? '0%' : value < 0.1 ? '<0.1%' : `${value >= 10 ? Math.round(value) : value.toFixed(1)}%`;

/** How many mounts the header shows; the rest wait in a menu. */
const GAUGES = 3;

function MountDetails({ mount }: { mount: Mount }) {
    const rows = [
        ['Used', `${formatBytes(mount.used)} of ${formatBytes(mount.size)}`],
        ['Free', formatBytes(mount.available)],
        [
            'Inodes',
            mount.inodes
                ? `${mount.inodes.used.toLocaleString()} of ${mount.inodes.total.toLocaleString()} (${inodePercent(mount)}%)`
                : 'No limit',
        ],
        ['Type', mount.filesystem],
        ['Device', mount.device],
    ];
    return (
        <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 font-normal tabular-nums">
            {rows.map(([term, value]) => (
                <Fragment key={term}>
                    <dt className="text-muted-foreground">{term}</dt>
                    <dd className="text-right wrap-anywhere">{value}</dd>
                </Fragment>
            ))}
        </dl>
    );
}

function MountGauge({ mount, onScan }: { mount: Mount; onScan: (path: string) => void }) {
    const space = percent(mount.used, mount.available);
    const inodes = inodePercent(mount);
    return (
        <Tooltip side="bottom" align="end" className="px-3 py-2.5" content={<MountDetails mount={mount} />}>
            <button
                type="button"
                aria-label={`Scan ${mount.path}, ${space}% used, ${formatBytes(mount.available)} free`}
                onClick={() => onScan(mount.path)}
                className="group flex min-w-15 cursor-pointer items-center gap-2 rounded-full text-left whitespace-nowrap outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-offset-2 focus-visible:ring-offset-background sm:gap-2.5"
            >
                <GaugeRing value={space} />
                <span className="flex min-w-0 flex-col">
                    <span className="max-w-32 truncate font-mono text-xs/4 font-medium text-foreground/85 transition-colors group-hover:text-foreground">
                        {mount.path}
                    </span>
                    {inodes >= 75 ? (
                        <span className={cn('truncate text-[11px]/4 tabular-nums', textTone(inodes))}>
                            {inodes}% inodes
                        </span>
                    ) : (
                        <span className="truncate text-[11px]/4 text-muted-foreground tabular-nums max-sm:hidden">
                            {formatMemoryPair(mount.used, mount.size)}
                        </span>
                    )}
                </span>
            </button>
        </Tooltip>
    );
}

function MountGauges({ mounts, onScan }: { mounts: Mount[]; onScan: (path: string) => void }) {
    const strain = (mount: Mount) =>
        mount.path === '/' ? Infinity : Math.max(percent(mount.used, mount.available), inodePercent(mount));
    const shown = new Set(mounts.toSorted((a, b) => strain(b) - strain(a)).slice(0, GAUGES));
    const rest = mounts.filter((mount) => !shown.has(mount));
    return (
        <>
            {mounts
                .filter((mount) => shown.has(mount))
                .map((mount) => (
                    <MountGauge key={mount.path} mount={mount} onScan={onScan} />
                ))}
            {rest.length > 0 && (
                <DropdownMenu>
                    <DropdownMenuTrigger
                        render={
                            <button
                                type="button"
                                aria-label={`${rest.length} more mounts`}
                                className="size-10 shrink-0 cursor-pointer rounded-full border border-border/70 text-xs text-muted-foreground tabular-nums transition-colors outline-none hover:border-foreground/25 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                                +{rest.length}
                            </button>
                        }
                    />
                    <DropdownMenuContent align="end" className="max-w-[calc(100vw-2rem)] min-w-64">
                        {rest.map((mount) => (
                            <DropdownMenuItem
                                key={mount.path}
                                className="gap-4 text-xs tabular-nums"
                                onClick={() => onScan(mount.path)}
                            >
                                <span className="min-w-0 flex-1 truncate font-mono">{mount.path}</span>
                                <span className="text-muted-foreground">
                                    {formatMemoryPair(mount.used, mount.size)}
                                </span>
                                <span className={textTone(percent(mount.used, mount.available))}>
                                    {percent(mount.used, mount.available)}%
                                </span>
                            </DropdownMenuItem>
                        ))}
                    </DropdownMenuContent>
                </DropdownMenu>
            )}
        </>
    );
}

const ROW =
    'grid grid-cols-[1rem_minmax(0,1fr)_3rem_4.25rem] items-center gap-x-3 px-4 @2xl:grid-cols-[1rem_minmax(0,1fr)_3.5rem_5rem_1rem] @2xl:gap-x-4';

interface MenuTarget {
    /** The folder the entry was listed in. */
    parent: string;
    path: string;
    entry: UsageEntry;
    anchor: MenuAnchor;
}

function EntryRow({
    entry,
    total,
    selected,
    deleting,
    onOpen,
    onMenu,
}: {
    entry: UsageEntry;
    total: number | null;
    /** Its menu is open. */
    selected: boolean;
    deleting: boolean;
    onOpen: () => void;
    onMenu: (anchor: MenuAnchor) => void;
}) {
    const folder = entry.kind === 'directory';
    return (
        <li className="border-b border-border/40 last:border-b-0">
            <button
                type="button"
                title={folder ? `Open ${entry.name}` : `Show ${entry.name} in Files`}
                aria-haspopup="menu"
                disabled={deleting}
                onClick={onOpen}
                onContextMenu={(event) => {
                    event.preventDefault();
                    const { clientX, clientY } = event;
                    onMenu({ getBoundingClientRect: () => new DOMRect(clientX, clientY, 0, 0) });
                }}
                className={cn(
                    ROW,
                    'group w-full cursor-pointer py-2 text-left text-[13px] transition-colors outline-none hover:bg-muted/40 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset disabled:cursor-default disabled:opacity-50',
                    selected && 'bg-muted/40',
                )}
            >
                {/* A scan does not say where a link leads, so it cannot be drawn as what it points to. */}
                {entry.kind === 'symlink' ? (
                    <Link2 aria-hidden strokeWidth={1.75} className="size-4 text-muted-foreground" />
                ) : (
                    <EntryIcon entry={{ name: entry.name, type: entry.kind, target_type: null, mode: '' }} />
                )}
                <span className="truncate text-foreground">{entry.name}</span>
                <span className="text-right text-xs text-muted-foreground tabular-nums">
                    {total === null ? '—' : formatShare(share(entry.size, total))}
                </span>
                <span
                    className={cn(
                        'text-right whitespace-nowrap tabular-nums',
                        entry.size === 0 ? 'text-muted-foreground' : 'text-foreground',
                    )}
                >
                    {formatBytes(entry.size)}
                </span>
                {deleting ? (
                    <Loader2 aria-label="Deleting" className="size-4 animate-spin @max-2xl:hidden" />
                ) : (
                    <ChevronRight
                        aria-hidden
                        className={cn(
                            'size-4 text-muted-foreground/40 transition-colors group-hover:text-foreground @max-2xl:hidden',
                            !folder && 'invisible',
                        )}
                    />
                )}
            </button>
        </li>
    );
}

function Notice({ warning, children }: { warning?: boolean; children: ReactNode }) {
    return (
        <p className="flex items-baseline gap-2 border-b border-border/60 px-4 py-2.5 text-xs text-muted-foreground">
            <span
                aria-hidden
                className={cn(
                    'size-1.5 shrink-0 -translate-y-px rounded-full',
                    warning ? 'bg-warning' : 'bg-muted-foreground/40',
                )}
            />
            <span>{children}</span>
        </p>
    );
}

const FLUSH = 'min-h-full border-0! bg-transparent!';

/** Mounts and one folder at a time of what fills them. The host is asked only on a click. */
export function DiskUsage({
    serverId,
    headerSlot,
    onBrowse,
}: {
    serverId: number;
    /** Where the mounts go: the page header, while this view is on show. */
    headerSlot: HTMLElement | null;
    /** Shows a folder in Files, and opens `file` in it when given. */
    onBrowse: (folder: string, file?: string) => void;
}) {
    const base = `/servers/${serverId}`;
    const [mounts, setMounts] = useState<Mount[] | null>(null);
    const [mountsError, setMountsError] = useState<string | null>(null);
    const [loadingMounts, setLoadingMounts] = useState(false);
    const [path, setPath] = useState<string | null>(null);
    const [folders, setFolders] = useState<Record<string, FolderUsage | undefined>>({});
    const [scanning, setScanning] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const busy = useRef(false);
    const [doomed, setDoomed] = useState<{ path: string; entry: UsageEntry } | null>(null);
    const [deleting, setDeleting] = useState<ReadonlySet<string>>(new Set());
    const [menu, setMenu] = useState<MenuTarget | null>(null);
    const [menuOpen, setMenuOpen] = useState(false);

    const loadMounts = useCallback(async () => {
        setLoadingMounts(true);
        try {
            setMounts(await (await send(`${base}/disk-mounts`)).json());
            setMountsError(null);
        } catch (failure) {
            setMountsError((failure as Error).message);
        } finally {
            setLoadingMounts(false);
        }
    }, [base]);

    useEffect(() => {
        void loadMounts();
    }, [loadMounts]);

    const scan = async (folder: string) => {
        if (busy.current) return;
        busy.current = true;
        setPath(folder);
        setScanning(folder);
        setError(null);
        try {
            const response = await send(`${base}/disk-usage?${new URLSearchParams({ file_path: folder })}`);
            const usage: FolderUsage = await response.json();
            setFolders((all) => ({ ...all, [folder]: usage }));
        } catch (failure) {
            setError((failure as FileRequestError).message);
        } finally {
            busy.current = false;
            setScanning(null);
        }
    };

    /** A folder already scanned is shown as it was; only Refresh walks it again. */
    const open = (folder: string) => {
        if (busy.current) return;
        if (!folders[folder]) return void scan(folder);
        setPath(folder);
        setError(null);
    };

    const stop = () => void send(`${base}/disk-usage`, 'DELETE').catch((failure: Error) => setError(failure.message));

    const remove = async () => {
        if (!doomed || deleteBlock(doomed.path, mounts ?? [])) return;
        const { path: target, entry } = doomed;
        setDeleting((paths) => new Set(paths).add(target));
        try {
            await filesApi(`${base}/files`).remove(target);
            setFolders((all) => withoutDeleted(all, target, entry.size));
            toast.success(`Deleted ${entry.name}`);
        } catch (failure) {
            toast.error((failure as Error).message);
        } finally {
            setDeleting((paths) => new Set([...paths].filter((each) => each !== target)));
            void loadMounts();
        }
    };

    const copyPath = async (target: string) => {
        if (await copyText(target)) toast.success('Path copied');
    };

    const openInFiles = (parent: string, entry: UsageEntry) => {
        const target = joinPath(parent, entry.name);
        if (entry.kind === 'directory') onBrowse(target);
        else onBrowse(parent, entry.kind === 'file' ? target : undefined);
    };

    const usage = path === null ? undefined : folders[path];
    const folder = usage?.path ?? path;
    const disk = mountOf(folder ?? '/', mounts ?? []);
    const inside = disk !== undefined && folder !== null && folder !== disk.path;

    return (
        <div data-testid="disk-usage" className="@container flex min-h-0 flex-1 flex-col gap-3">
            {headerSlot && mounts && createPortal(<MountGauges mounts={mounts} onScan={open} />, headerSlot)}
            {mountsError && (
                <p role="alert" className="text-xs text-destructive">
                    {mountsError}
                </p>
            )}

            <section
                aria-label="Folder sizes"
                className="flex min-h-[320px] flex-1 flex-col overflow-hidden rounded-xl border border-border/60 bg-card"
            >
                <div className="flex h-11 shrink-0 items-center gap-1 border-b border-border/60 pr-2 pl-3">
                    {folder !== null && folder !== '/' && (
                        <ActionButton label="Up one folder" onClick={() => open(parentPath(folder))}>
                            <ArrowUp />
                        </ActionButton>
                    )}
                    <nav aria-label="Scanned folder" className="flex min-w-0 flex-1 items-center">
                        {path === null ? (
                            <span className="px-1 text-xs text-muted-foreground">No folder scanned</span>
                        ) : (
                            <PathTrail path={path} onOpen={open} />
                        )}
                    </nav>
                    <p className="flex shrink-0 items-center gap-4 px-2 text-xs whitespace-nowrap text-muted-foreground tabular-nums">
                        {(inside || !disk) && scanning === null && usage?.total != null && (
                            <span>
                                <span className="@max-2xl:hidden">This folder </span>
                                <span className="font-medium text-foreground">{formatBytes(usage.total)}</span>
                            </span>
                        )}
                        {disk && (
                            <span className={cn(inside && '@max-2xl:hidden')}>
                                <span className="@max-2xl:hidden">Total used </span>
                                <span className="font-medium text-foreground">{formatBytes(disk.used)}</span> of{' '}
                                {formatBytes(disk.size)}
                            </span>
                        )}
                    </p>
                    {folder !== null && (
                        <ActionButton label="Open in Files" onClick={() => onBrowse(folder)}>
                            <FolderOpen />
                        </ActionButton>
                    )}
                    {scanning !== null ? (
                        <ActionButton label="Cancel scan" onClick={stop}>
                            <Square />
                        </ActionButton>
                    ) : (
                        <ActionButton
                            label={path === null ? 'Refresh mounts' : 'Scan again'}
                            disabled={loadingMounts}
                            onClick={() => {
                                void loadMounts();
                                if (path !== null) void scan(path);
                            }}
                        >
                            <RefreshCw className={cn(loadingMounts && 'animate-spin')} />
                        </ActionButton>
                    )}
                </div>

                <div className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto" aria-busy={scanning !== null}>
                    {scanning !== null ? (
                        <TableEmpty
                            className={cn(FLUSH, 'wrap-anywhere')}
                            icon={<Loader2 className="size-6 animate-spin" strokeWidth={1.5} />}
                            title={`Scanning ${scanning}`}
                            hint="It runs at low priority and stops after 45 seconds."
                        />
                    ) : error ? (
                        <TableEmpty
                            className={cn(FLUSH, 'wrap-anywhere')}
                            icon={<TriangleAlert className="size-7" strokeWidth={1.5} />}
                            title="Scan did not finish"
                            hint={error}
                        />
                    ) : !usage ? (
                        <TableEmpty
                            className={FLUSH}
                            icon={<HardDrive className="size-8" strokeWidth={1.5} />}
                            title="See what fills the disk"
                            hint="A scan reads a lot from the disk, so it starts only when you ask."
                            action={
                                <Button type="button" variant="outline" size="sm" onClick={() => open('/')}>
                                    Scan /
                                </Button>
                            }
                        />
                    ) : (
                        <>
                            {(usage.total === null || usage.truncated) && (
                                <Notice warning>
                                    {usage.total === null
                                        ? 'Partial result: the time limit was reached, so some folders are missing.'
                                        : `Only the ${usage.entries.length} largest entries are listed.`}
                                </Notice>
                            )}
                            {(usage.path === '/var/lib/docker' || usage.path.startsWith('/var/lib/docker/')) && (
                                <Notice>
                                    Docker owns these files. Free space with{' '}
                                    <a href="#cleanup" className="text-foreground underline underline-offset-2">
                                        Docker cleanup
                                    </a>
                                    , not by deleting them.
                                </Notice>
                            )}
                            {usage.entries.length === 0 && usage.total !== null && (
                                <TableEmpty
                                    className={FLUSH}
                                    icon={<FolderOpen className="size-8" strokeWidth={1.5} />}
                                    title="This folder is empty"
                                />
                            )}
                            {usage.entries.length > 0 && (
                                <>
                                    <div
                                        aria-hidden
                                        className={cn(
                                            ROW,
                                            'sticky top-0 z-10 h-9 border-b border-border/60 bg-(--card) text-xs text-muted-foreground',
                                        )}
                                    >
                                        <span className="col-span-2">Name</span>
                                        <span className="text-right">Share</span>
                                        <span className="text-right">Size</span>
                                    </div>
                                    <ul>
                                        {usage.entries.map((entry) => {
                                            const target = joinPath(usage.path, entry.name);
                                            return (
                                                <EntryRow
                                                    key={entry.name}
                                                    entry={entry}
                                                    total={usage.total}
                                                    selected={menuOpen && menu?.path === target}
                                                    deleting={deleting.has(target)}
                                                    onOpen={() =>
                                                        entry.kind === 'directory' ? open(target) : onBrowse(usage.path)
                                                    }
                                                    onMenu={(anchor) => {
                                                        setMenu({ parent: usage.path, path: target, entry, anchor });
                                                        setMenuOpen(true);
                                                    }}
                                                />
                                            );
                                        })}
                                    </ul>
                                </>
                            )}
                        </>
                    )}
                </div>
            </section>
            <DropdownMenu open={menuOpen} onOpenChange={setMenuOpen}>
                <DropdownMenuContent anchor={menu?.anchor} align="start" className="min-w-40">
                    {menu && (
                        <>
                            <DropdownMenuItem onClick={() => openInFiles(menu.parent, menu.entry)}>
                                <FolderOpen />
                                Open in Files
                            </DropdownMenuItem>
                            <DropdownMenuItem onClick={() => void copyPath(menu.path)}>
                                <Copy />
                                Copy path
                            </DropdownMenuItem>
                            <DropdownMenuSeparator />
                            <DeleteItem
                                blocked={deleteBlock(menu.path, mounts ?? [])}
                                onClick={() => setDoomed({ path: menu.path, entry: menu.entry })}
                            />
                        </>
                    )}
                </DropdownMenuContent>
            </DropdownMenu>
            <ConfirmDialog
                open={doomed !== null}
                onClose={() => setDoomed(null)}
                onConfirm={() => void remove()}
                title={doomed?.entry.kind === 'directory' ? 'Delete this folder?' : 'Delete this file?'}
                description={
                    doomed?.entry.kind === 'directory'
                        ? 'The folder and everything in it will be removed from the server. This cannot be undone.'
                        : 'It will be removed from the server. This cannot be undone.'
                }
                typeToConfirm={doomed?.entry.kind === 'directory' ? doomed.entry.name : undefined}
            >
                {doomed && (
                    <dl className="mt-3 grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 text-xs">
                        <dt className="text-muted-foreground">Path</dt>
                        <dd className="font-mono wrap-anywhere">{doomed.path}</dd>
                        <dt className="text-muted-foreground">Type</dt>
                        <dd>{{ directory: 'Folder', file: 'File', symlink: 'Link' }[doomed.entry.kind]}</dd>
                        <dt className="text-muted-foreground">Size</dt>
                        <dd className="tabular-nums">{formatBytes(doomed.entry.size)}</dd>
                    </dl>
                )}
            </ConfirmDialog>
        </div>
    );
}
