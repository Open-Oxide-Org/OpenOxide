import {
    Eye,
    EyeOff,
    FilePlus,
    FolderOpen,
    FolderPlus,
    Loader2,
    Lock,
    Maximize2,
    Minimize2,
    PanelLeftClose,
    PanelLeftOpen,
    RefreshCw,
    Upload,
} from 'lucide-react';
import {
    type ChangeEvent,
    type CSSProperties,
    type Dispatch,
    type ReactNode,
    type SetStateAction,
    useCallback,
    useDeferredValue,
    useEffect,
    useMemo,
    useRef,
    useState,
} from 'react';
import { useRetained } from '../../../hooks/useRetained';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { ConfirmDialog, ToolbarButton, ToolbarSearch, useViewMode, ViewToggle } from '../../ListKit';
import { ExplorerResizeHandle, useExplorerWidth } from '../../services/studio/explorerResize';
import { ActionButton } from '../../services/studio/RowActions';
import { TabBar } from '../../ui/tab-bar';
import { TableEmpty } from '../../ui/table';
import { DiskUsage } from './DiskUsage';
import {
    baseName,
    type DirectoryListing,
    type FileEntry,
    type FileRequestError,
    type FilesApi,
    filesApi,
    type FilesPlace,
    isFolder,
    joinPath,
    MAX_UPLOAD_BYTES,
    parentPath,
} from './files/api';
import { EntryMenu, type MenuTarget } from './files/EntryMenu';
import { EntryGrid, EntryTable, type MenuAnchor } from './files/EntryViews';
import { FileViewer } from './files/FileViewer';
import { FolderTree } from './files/FolderTree';
import { NameDialog } from './files/NameDialog';
import { PathBar } from './files/PathBar';

type Naming = { kind: 'file' | 'folder' } | { kind: 'rename'; path: string };

const flush = 'min-h-0 flex-1 rounded-none! border-0! bg-transparent!';

function tally(shown: number, total: number, filtered: boolean) {
    const all = total.toLocaleString();
    if (filtered) return `${shown.toLocaleString()} of ${all} items`;
    const items = `${shown.toLocaleString()} ${shown === 1 ? 'item' : 'items'}`;
    return shown < total ? `${items} · ${(total - shown).toLocaleString()} hidden` : items;
}

/** The server's whole filesystem, for those who administer it. */
export function FileTreeSection({
    serverId,
    canAdminister,
    active,
    headerSlot,
}: {
    serverId: number;
    canAdminister: boolean;
    active: boolean;
    headerSlot: HTMLElement | null;
}) {
    const api = useMemo(() => filesApi(`/servers/${serverId}/files`), [serverId]);
    if (!canAdminister) {
        return (
            <TableEmpty
                icon={<Lock className="size-8" strokeWidth={1.5} />}
                title="Files are for admins"
                hint="Ask a workspace owner or admin to manage this server’s files."
            />
        );
    }
    return <ServerFiles key={serverId} serverId={serverId} api={api} active={active} headerSlot={headerSlot} />;
}

const SERVER_VIEWS = [
    { id: 'files', label: 'Files' },
    { id: 'usage', label: 'Disk usage' },
] as const;

type ServerView = (typeof SERVER_VIEWS)[number]['id'];

function ServerFiles({
    serverId,
    api,
    active,
    headerSlot,
}: {
    serverId: number;
    api: FilesApi;
    active: boolean;
    headerSlot: HTMLElement | null;
}) {
    const [view, setView] = useState<ServerView>('files');
    const [reveal, setReveal] = useState<{ path: string; file?: string } | null>(null);
    /** Mounted on first visit, then kept so its scans survive a look at the files. */
    const [measured, setMeasured] = useState(false);
    const select = (next: ServerView) => {
        setView(next);
        if (next === 'usage') setMeasured(true);
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            <TabBar size="sm" tabs={[...SERVER_VIEWS]} current={view} onSelect={select} />
            <div className={view === 'files' ? 'contents' : 'hidden'}>
                <FileManager api={api} place="server" active={active && view === 'files'} reveal={reveal} />
            </div>
            {measured && (
                <div className={view === 'usage' ? 'contents' : 'hidden'}>
                    <DiskUsage
                        serverId={serverId}
                        headerSlot={view === 'usage' ? headerSlot : null}
                        onBrowse={(path, file) => {
                            setReveal({ path, file });
                            setView('files');
                        }}
                    />
                </div>
            )}
        </div>
    );
}

/** Why a container's files cannot be shown at all, by the status the panel answered with. */
const CONTAINER_REFUSALS: Partial<Record<number, string>> = {
    403: 'Files are for admins',
    409: 'Container unavailable',
    422: 'This container cannot be browsed',
};

/** Browses one filesystem. `api` must be stable, and a different one needs a different `key`. */
export function FileManager({
    api,
    place,
    active,
    leading,
    fullscreenState,
    reveal,
}: {
    api: FilesApi;
    place: FilesPlace;
    active: boolean;
    /** Picks which filesystem is shown; it heads the folder tree's column. */
    leading?: ReactNode;
    /** Held by a caller that swaps filesystems, so fullscreen outlasts the remount. */
    fullscreenState?: [boolean, Dispatch<SetStateAction<boolean>>];
    /** A folder to jump to, and a file in it to open; a new object jumps again. */
    reveal?: { path: string; file?: string } | null;
}) {
    const [current, setCurrent] = useState('/');
    /** A folder still being listed. The one on show stays, and stays usable, until it answers. */
    const [opening, setOpening] = useState<string | null>(null);
    const [listings, setListings] = useState<Record<string, DirectoryListing | undefined>>({});
    const [failures, setFailures] = useState<Record<string, FileRequestError | undefined>>({});
    const [loading, setLoading] = useState<Set<string>>(() => new Set());
    const [expanded, setExpanded] = useState<Set<string>>(() => new Set(['/']));
    const [view, setView] = useViewMode('server-files', 'list');
    const [search, setSearch] = useState('');
    const [showHidden, setShowHidden] = useState(false);
    const [treeOpen, setTreeOpen] = useState(() => typeof window !== 'undefined' && window.innerWidth >= 1024);
    const ownFullscreen = useState(false);
    const [fullscreen, setFullscreen] = fullscreenState ?? ownFullscreen;
    const treeWidth = useExplorerWidth('files-explorer-width');
    const [opened, setOpened] = useState<string | null>(null);
    const [naming, setNaming] = useState<Naming | null>(null);
    const named = useRetained(naming);
    const [doomed, setDoomed] = useState<{ path: string; entry: FileEntry } | null>(null);
    const [menu, setMenu] = useState<MenuTarget | null>(null);
    const [menuOpen, setMenuOpen] = useState(false);
    const [uploading, setUploading] = useState(false);
    const picker = useRef<HTMLInputElement>(null);
    const navigation = useRef(0);
    const started = useRef(false);
    const listed = useRef(new Set<string>());

    const load = useCallback(
        async (path: string) => {
            setLoading((paths) => new Set(paths).add(path));
            try {
                const listing = await api.list(path);
                listed.current.add(path).add(listing.path);
                // A symlinked folder answers with where it really is.
                setListings((all) => ({ ...all, [path]: listing, [listing.path]: listing }));
                setFailures((all) => ({ ...all, [path]: undefined }));
                return listing;
            } catch (failure) {
                setFailures((all) => ({ ...all, [path]: failure as FileRequestError }));
                return null;
            } finally {
                setLoading((paths) => {
                    const next = new Set(paths);
                    next.delete(path);
                    return next;
                });
            }
        },
        [api],
    );

    const open = useCallback(
        async (path: string) => {
            const turn = ++navigation.current;
            const arrive = (at: string) => {
                setCurrent(at);
                setSearch('');
                setOpening(null);
            };
            const known = listed.current.has(path);
            if (known) arrive(path);
            else setOpening(path);
            const listing = await load(path);
            if (turn !== navigation.current) return;
            if (!known) arrive(listing?.path ?? path);
            if (!listing) return;
            setCurrent(listing.path);
            const parts = listing.path.split('/').filter(Boolean);
            setExpanded((paths) => {
                const next = new Set(paths).add('/');
                parts.forEach((_, index) => next.add(`/${parts.slice(0, index + 1).join('/')}`));
                return next;
            });
            // The tree draws a folder's branch only once its parents have been listed.
            parts.forEach((_, index) => {
                const ancestor = `/${parts.slice(0, index).join('/')}`;
                if (!listed.current.has(ancestor)) void load(ancestor);
            });
        },
        [load],
    );

    useEffect(() => {
        if (!active || started.current) return;
        started.current = true;
        void open('/');
    }, [active, open]);

    useEffect(() => {
        if (!reveal) return;
        started.current = true;
        void open(reveal.path).then(() => reveal.file && setOpened(reveal.file));
    }, [reveal, open]);

    useEffect(() => {
        if (!fullscreen) return;
        const onKey = (event: globalThis.KeyboardEvent) => {
            if (event.key !== 'Escape') return;
            // An open menu, dialog or file takes Escape first, and so does a filter being cleared.
            if (document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"], [role="listbox"]'))
                return;
            if (event.target instanceof HTMLInputElement && event.target.value !== '') return;
            setFullscreen(false);
        };
        window.addEventListener('keydown', onKey, true);
        return () => window.removeEventListener('keydown', onKey, true);
    }, [fullscreen, setFullscreen]);
    // The sidebar stays in reach around the edges, and a hidden tab must not come back covering the page.
    if (fullscreen && !active) setFullscreen(false);

    const toggle = useCallback(
        (path: string, opening: boolean) => {
            setExpanded((paths) => {
                const next = new Set(paths);
                if (opening) next.add(path);
                else next.delete(path);
                return next;
            });
            if (opening && !listed.current.has(path)) void load(path);
        },
        [load],
    );
    const openFromTree = useCallback(
        (path: string) => {
            // On a narrow screen the tree covers the folder it just opened.
            if (window.innerWidth < 768) setTreeOpen(false);
            void open(path);
        },
        [open],
    );

    const listing = listings[current];
    const failure = failures[current];
    const refusal =
        place === 'container' && current === '/' && failure ? CONTAINER_REFUSALS[failure.status] : undefined;
    const busy = opening !== null || loading.has(current);
    const writable = listing?.writable ?? false;
    const query = useDeferredValue(search.trim().toLowerCase());
    const entries = useMemo(
        () =>
            listing?.entries.filter(
                (entry) =>
                    (showHidden || query !== '' || !entry.name.startsWith('.')) &&
                    entry.name.toLowerCase().includes(query),
            ) ?? [],
        [listing, showHidden, query],
    );

    /** Runs a change and re-reads the folder, whatever the outcome. */
    const change = async (action: () => Promise<unknown>, done: string) => {
        try {
            await action();
            toast.success(done);
            return true;
        } catch (failure) {
            toast.error((failure as Error).message);
            return false;
        } finally {
            void load(current);
        }
    };

    const forget = (path: string) => {
        const gone = (key: string) => key === path || key.startsWith(`${path}/`);
        listed.current.forEach((key) => gone(key) && listed.current.delete(key));
        setListings((all) => Object.fromEntries(Object.entries(all).filter(([key]) => !gone(key))));
    };

    const openEntry = useCallback(
        (entry: FileEntry) => {
            const path = joinPath(current, entry.name);
            if (isFolder(entry)) void open(path);
            else setOpened(path);
        },
        [current, open],
    );

    const showMenu = useCallback((entry: FileEntry, anchor: MenuAnchor) => {
        if (!entry.usable) return;
        setMenu({ entry, anchor });
        setMenuOpen(true);
    }, []);

    const upload = async (event: ChangeEvent<HTMLInputElement>) => {
        const chosen = Array.from(event.target.files ?? []);
        event.target.value = '';
        const directory = current;
        setUploading(true);
        for (const file of chosen) {
            if (file.size > MAX_UPLOAD_BYTES) {
                toast.error(`${file.name} is larger than 25 MiB.`);
                continue;
            }
            await change(() => api.upload(directory, file), `Uploaded ${file.name}`);
        }
        setUploading(false);
    };

    const submitName = async (name: string) => {
        if (!naming) return false;
        if (naming.kind === 'rename') {
            const done = await change(() => api.rename(naming.path, name), `Renamed to ${name}`);
            if (done) forget(naming.path);
            return done;
        }
        const directory = current;
        const create = naming.kind === 'file' ? api.createFile : api.createFolder;
        const done = await change(() => create(directory, name), `Created ${name}`);
        if (done && naming.kind === 'file') setOpened(joinPath(directory, name));
        return done;
    };

    const remove = async () => {
        if (!doomed) return;
        const { path } = doomed;
        if (await change(() => api.remove(path), `Deleted ${baseName(path)}`)) forget(path);
    };

    const pathOf = (entry: FileEntry) => joinPath(current, entry.name);
    const locked = listing && !writable ? ' (this folder is read only)' : '';
    const tools = [
        { label: `New file${locked}`, icon: FilePlus, run: () => setNaming({ kind: 'file' }), disabled: !writable },
        {
            label: `New folder${locked}`,
            icon: FolderPlus,
            run: () => setNaming({ kind: 'folder' }),
            disabled: !writable,
        },
        {
            label: `Upload files${locked}`,
            icon: uploading ? Loader2 : Upload,
            run: () => picker.current?.click(),
            disabled: !writable || uploading,
            spinning: uploading,
        },
        { label: 'Refresh', icon: RefreshCw, run: () => !busy && void load(current), spinning: busy },
    ];
    // A new folder or filter starts from the top.
    const key = `${current}\n${query}\n${showHidden}`;
    const contents = {
        entries,
        menuEntry: menuOpen && menu ? menu.entry : null,
        onOpen: openEntry,
        onMenu: showMenu,
    };

    return (
        <div
            data-testid="file-manager"
            className={cn(
                '@container flex flex-col overflow-hidden rounded-xl border bg-card',
                fullscreen
                    ? 'fixed inset-2 z-40 border-border shadow-2xl sm:inset-6'
                    : 'min-h-[420px] flex-1 border-border/60',
            )}
        >
            <div className="flex shrink-0 flex-col border-b border-border/60 bg-muted/30 @3xl:flex-row">
                {leading && (
                    <div
                        style={{ '--explorer-w': `${treeWidth.width}px` } as CSSProperties}
                        className="flex h-9 shrink-0 border-b border-border/60 @3xl:h-auto @3xl:w-(--explorer-w) @3xl:border-r @3xl:border-b-0"
                    >
                        {leading}
                    </div>
                )}
                <div className="@container min-w-0 flex-1">
                    <div className="flex flex-col @3xl:h-10 @3xl:flex-row">
                        <div className="flex h-10 min-w-0 flex-1 items-center gap-1 px-1.5">
                            <ActionButton
                                label={treeOpen ? 'Hide folder tree' : 'Show folder tree'}
                                aria-pressed={treeOpen}
                                onClick={() => setTreeOpen(!treeOpen)}
                            >
                                {treeOpen ? <PanelLeftClose /> : <PanelLeftOpen />}
                            </ActionButton>
                            <span aria-hidden className="mr-0.5 h-4 w-px shrink-0 bg-border/60" />
                            <PathBar path={current} onOpen={(path) => void open(path)} />
                        </div>
                        <div className="flex h-10 min-w-0 items-center gap-0.5 px-1.5 @max-3xl:border-t @max-3xl:border-border/60">
                            <div className="mr-1 flex min-w-0 flex-1 @3xl:w-52 @3xl:flex-none [&>label]:h-7 [&>label]:min-w-0 [&>label]:rounded-md [&>label]:border-border/60 [&>label]:px-2">
                                <ToolbarSearch
                                    value={search}
                                    onChange={setSearch}
                                    placeholder="Filter…"
                                    shortcut={active}
                                    hint={false}
                                    clearable
                                />
                            </div>
                            <div className="mr-0.5 flex shrink-0 [&>div]:h-7 [&>div]:border-border/60">
                                <ViewToggle view={view} onChange={setView} />
                            </div>
                            <ActionButton
                                label={showHidden ? 'Hide hidden files' : 'Show hidden files'}
                                aria-pressed={showHidden}
                                onClick={() => setShowHidden(!showHidden)}
                            >
                                {showHidden ? <Eye /> : <EyeOff />}
                            </ActionButton>
                            {tools.map(({ label, icon: Icon, run, disabled, spinning }) => (
                                <ActionButton key={label} label={label} disabled={disabled} onClick={run}>
                                    <Icon className={spinning ? 'animate-spin' : undefined} />
                                </ActionButton>
                            ))}
                            <span aria-hidden className="mx-0.5 h-4 w-px shrink-0 bg-border/60" />
                            <ActionButton
                                label={fullscreen ? 'Exit fullscreen (Esc)' : 'Fullscreen'}
                                onClick={() => setFullscreen(!fullscreen)}
                            >
                                {fullscreen ? <Minimize2 /> : <Maximize2 />}
                            </ActionButton>
                            <input ref={picker} type="file" multiple hidden onChange={(event) => void upload(event)} />
                        </div>
                    </div>
                </div>
            </div>

            <div className="relative flex min-h-0 flex-1">
                {treeOpen && (
                    <>
                        <aside
                            style={{ '--explorer-w': `${treeWidth.width}px` } as CSSProperties}
                            className="flex w-(--explorer-w) max-w-[60%] shrink-0 flex-col border-r border-border/60 bg-muted/30 @max-2xl:absolute @max-2xl:inset-y-0 @max-2xl:left-0 @max-2xl:z-20 @max-2xl:w-60 @max-2xl:max-w-none @max-2xl:bg-card @max-2xl:shadow-xl"
                        >
                            <FolderTree
                                listings={listings}
                                expanded={expanded}
                                loading={loading}
                                current={opening ?? current}
                                showHidden={showHidden}
                                onToggle={toggle}
                                onOpen={openFromTree}
                            />
                        </aside>
                        <ExplorerResizeHandle {...treeWidth} className="hidden @2xl:block" />
                    </>
                )}
                <div className="@container relative min-w-0 flex-1">
                    {/* Taken out of the flow, so a long folder scrolls here instead of growing the page. */}
                    <div
                        aria-busy={busy}
                        className={cn(
                            'absolute inset-0 flex flex-col transition-opacity duration-150 motion-reduce:transition-none',
                            // Late, so a quick folder does not blink.
                            opening !== null && listing && 'opacity-50 delay-200',
                        )}
                    >
                        {failure ? (
                            <TableEmpty
                                className={flush}
                                title={refusal ?? 'Could not open this folder'}
                                hint={failure.message}
                                action={
                                    current !== '/' ? (
                                        <ToolbarButton label="Go up" onClick={() => void open(parentPath(current))} />
                                    ) : (
                                        place !== 'server' && (
                                            <ToolbarButton label="Try again" onClick={() => void load(current)} />
                                        )
                                    )
                                }
                            />
                        ) : !listing ? (
                            <TableEmpty
                                className={`appear-late ${flush}`}
                                icon={<Loader2 className="size-6 animate-spin" strokeWidth={1.5} />}
                                title={`Asking the ${place}…`}
                            />
                        ) : entries.length === 0 ? (
                            <TableEmpty
                                className={flush}
                                icon={<FolderOpen className="size-8" strokeWidth={1.5} />}
                                title={
                                    query
                                        ? 'Nothing matches'
                                        : listing.entries.length > 0
                                          ? 'Only hidden files here'
                                          : 'This folder is empty'
                                }
                                hint={query ? 'The filter looks at this folder only.' : undefined}
                            />
                        ) : view === 'grid' ? (
                            <EntryGrid key={key} {...contents} />
                        ) : (
                            <EntryTable key={key} {...contents} permissions={place !== 'bucket'} />
                        )}
                    </div>
                </div>
            </div>

            {!failure && (
                <p className="flex h-7 shrink-0 items-center border-t border-border/60 bg-muted/30 px-3 text-[11px] text-muted-foreground tabular-nums">
                    {listing && (
                        <span className="truncate">
                            {tally(entries.length, listing.entries.length, query !== '')}
                            {listing.truncated &&
                                ` · only the first ${place === 'bucket' ? '1,000' : '2,000'} entries of this folder are listed`}
                        </span>
                    )}
                </p>
            )}

            <EntryMenu
                target={menu}
                open={menuOpen}
                onOpenChange={setMenuOpen}
                onOpen={openEntry}
                onDownload={(entry) =>
                    void api.download(pathOf(entry)).catch((failure: Error) => toast.error(failure.message))
                }
                onCopyPath={(entry) =>
                    void copyText(pathOf(entry)).then((copied) => copied && toast.success('Path copied'))
                }
                onRename={(entry) => setNaming({ kind: 'rename', path: pathOf(entry) })}
                onDelete={(entry) => setDoomed({ path: pathOf(entry), entry })}
            />

            <NameDialog
                open={naming !== null}
                title={named?.kind === 'rename' ? 'Rename' : named?.kind === 'file' ? 'New file' : 'New folder'}
                description={named?.kind === 'rename' ? named.path : `In ${current}`}
                initial={named?.kind === 'rename' ? baseName(named.path) : ''}
                confirmLabel={named?.kind === 'rename' ? 'Rename' : 'Create'}
                onClose={() => setNaming(null)}
                onSubmit={submitName}
            />
            <ConfirmDialog
                open={doomed !== null}
                onClose={() => setDoomed(null)}
                onConfirm={() => void remove()}
                title={doomed?.entry.type === 'directory' ? 'Delete this folder?' : 'Delete this file?'}
                description={
                    doomed
                        ? `${doomed.path}${doomed.entry.type === 'directory' ? ' and everything in it' : ''} will be removed from the ${place}. This cannot be undone.${doomed.entry.warning ? ' This is a sensitive system path.' : ''}`
                        : ''
                }
                typeToConfirm={doomed?.entry.type === 'directory' ? doomed.entry.name : undefined}
            />
            <FileViewer
                api={api}
                place={place}
                folder={current}
                entries={entries}
                path={opened}
                onOpen={setOpened}
                onSaved={() => void load(current)}
            />
        </div>
    );
}
