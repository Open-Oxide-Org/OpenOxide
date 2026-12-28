import { ChevronRight, FilePlus, FolderX, Loader2, Trash2, Undo2 } from 'lucide-react';
import { useMemo, useState } from 'react';
import { revealScrollbar } from '../../lib/revealScrollbar';
import { cn } from '../../lib/utils';
import { FolderGlyph } from '../servers/show/files/glyphs';
import { useRowWindow } from '../servers/show/files/useRowWindow';
import { FileTypeIcon } from '../shared/FileTypeIcon';
import { Button } from '../ui/button';
import { DotLabel } from '../ui/dot-label';
import { TableEmpty } from '../ui/table';
import { FileMenuButton, fileMenuAt, ON_HOVER, ON_TOUCH, type OpenFileMenu } from './PatchFileMenu';
import { type Renaming, RenameInput } from './RenameInput';
import { PATCH_CHANGE, repoRows, repoTree, type RepoRow, type ServicePatchItem, type SourceListing } from './patches';

const ROW = 32;
const INDENT = 14;

/** Every file of the repository and the ones patches add: a folder tree, or the matching paths while searching. */
export function RepoFiles({
    listing,
    patches,
    search,
    selected,
    onOpen,
    onNew,
    onDelete,
    onMenu,
    renaming,
}: {
    listing: SourceListing | null;
    patches: ServicePatchItem[];
    search: string;
    selected: string | null;
    onOpen: (path: string) => void;
    /** Takes the folder with its closing `/`, empty at the top. */
    onNew: (folder: string) => void;
    /** Deletes the file, or restores one a patch deletes. */
    onDelete: (path: string) => void;
    onMenu: OpenFileMenu;
    /** The file whose row is a name field. */
    renaming: Renaming | null;
}) {
    const [open, setOpen] = useState(() => new Set<string>());
    const files = useMemo(() => {
        const paths = new Set(listing?.files.map((file) => file.path));
        for (const patch of patches) if (patch.operation !== 'delete') paths.add(patch.path);
        return [...paths].map((path) => ({ path }));
    }, [listing, patches]);
    const tree = useMemo(() => repoTree(files), [files]);
    const q = search.trim().toLowerCase();
    const rows = useMemo<RepoRow[]>(
        () =>
            q
                ? files
                      .filter((file) => file.path.toLowerCase().includes(q))
                      .map((file) => ({ path: file.path, name: file.path, depth: 0, folder: false }))
                : repoRows(tree, open),
        [files, tree, open, q],
    );
    const patched = useMemo(() => new Map(patches.map((patch) => [patch.path, patch])), [patches]);

    if (!listing || listing.unavailable) {
        return (
            <TableEmpty
                className={cn('flex-1 rounded-none! border-0! bg-transparent! px-4!', !listing && 'appear-late')}
                icon={
                    listing ? (
                        <FolderX className="size-8" strokeWidth={1.5} />
                    ) : (
                        <Loader2 className="size-8 animate-spin" strokeWidth={1.5} />
                    )
                }
                title={listing ? 'No files to browse' : 'Reading the repository…'}
                hint={listing?.unavailable ?? undefined}
            />
        );
    }

    const toggle = (path: string) =>
        setOpen((current) => {
            const next = new Set(current);
            if (!next.delete(path)) next.add(path);
            return next;
        });
    const create = (row: RepoRow) => {
        setOpen((current) => new Set(current).add(row.path));
        onNew(`${row.path}/`);
    };

    return (
        <>
            <FileRows
                rows={rows}
                open={open}
                patched={patched}
                selected={selected}
                onSelect={(row) => (row.folder ? toggle(row.path) : onOpen(row.path))}
                onNew={create}
                onDelete={onDelete}
                onMenu={onMenu}
                renaming={renaming}
            />
            <p className="shrink-0 border-t border-border/60 px-3 text-[11px] leading-6 text-muted-foreground">
                {q ? `${rows.length} of ` : ''}
                {files.length} {files.length === 1 ? 'file' : 'files'}
                {listing.truncated && ' · list cut short, type a path for others'}
            </p>
        </>
    );
}

function FileRows({
    rows,
    open,
    patched,
    selected,
    onSelect,
    onNew,
    onDelete,
    onMenu,
    renaming,
}: {
    rows: RepoRow[];
    open: Set<string>;
    patched: Map<string, ServicePatchItem>;
    selected: string | null;
    onSelect: (row: RepoRow) => void;
    onNew: (row: RepoRow) => void;
    onDelete: (path: string) => void;
    onMenu: OpenFileMenu;
    renaming: Renaming | null;
}) {
    const { scroller, rows: shown, focus } = useRowWindow(rows.length, ROW);

    return (
        <div className="relative min-h-0 flex-1">
            <div
                ref={scroller}
                onScroll={revealScrollbar}
                className="scrollbar-while-scrolling absolute inset-0 overflow-y-auto"
            >
                {rows.length === 0 && (
                    <p className="px-3 py-8 text-center text-xs text-muted-foreground">No files match your search.</p>
                )}
                <div className="relative" style={{ height: rows.length * ROW }} {...focus}>
                    {shown.map((index) => {
                        const row = rows[index];
                        const patch = row.folder ? undefined : patched.get(row.path);
                        const expanded = row.folder && open.has(row.path);
                        const nameAt = row.name.lastIndexOf('/') + 1;
                        const current = !row.folder && row.path === selected;
                        const deleted = patch?.operation === 'delete';
                        const action = row.folder
                            ? `New file in ${row.path}`
                            : `${deleted ? 'Restore' : 'Delete'} ${row.path}`;
                        if (!row.folder && row.path === renaming?.path) {
                            return (
                                <div
                                    key={row.path}
                                    data-row={index}
                                    // Its message may reach over the rows below.
                                    style={{ top: index * ROW, height: ROW, paddingLeft: 26 + row.depth * INDENT }}
                                    className="absolute inset-x-0 z-10 flex items-center bg-muted pr-2"
                                >
                                    <RenameInput {...renaming} />
                                </div>
                            );
                        }
                        return (
                            <div
                                key={row.path}
                                data-row={index}
                                onContextMenu={fileMenuAt(row.path, row.folder, onMenu)}
                                style={{ top: index * ROW, height: ROW }}
                                className={cn(
                                    'group absolute inset-x-0 flex items-center pr-2 text-[13px]',
                                    current
                                        ? 'bg-muted font-medium text-foreground'
                                        : 'text-foreground/75 hover:bg-muted hover:text-foreground',
                                )}
                            >
                                <button
                                    type="button"
                                    title={row.path}
                                    aria-expanded={row.folder ? expanded : undefined}
                                    aria-current={current}
                                    onClick={() => onSelect(row)}
                                    style={{ paddingLeft: 8 + row.depth * INDENT }}
                                    className="flex h-full min-w-0 flex-1 cursor-pointer items-center gap-1.5 pr-1 text-left outline-none focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset"
                                >
                                    <ChevronRight
                                        aria-hidden
                                        className={cn(
                                            'size-3 shrink-0 text-muted-foreground transition-transform duration-150',
                                            expanded && 'rotate-90',
                                            !row.folder && 'invisible',
                                        )}
                                    />
                                    {row.folder ? (
                                        <FolderGlyph open={expanded} className="h-[13px] w-4" />
                                    ) : (
                                        <FileTypeIcon path={row.path} />
                                    )}
                                    <span className="flex min-w-0 flex-1">
                                        <span className="min-w-0 truncate text-muted-foreground">
                                            {row.name.slice(0, nameAt)}
                                        </span>
                                        <span className="max-w-full shrink-0 truncate">{row.name.slice(nameAt)}</span>
                                    </span>
                                    {patch && (
                                        <DotLabel
                                            tone={PATCH_CHANGE[patch.operation].tone}
                                            className="shrink-0 text-[11px] font-normal text-muted-foreground"
                                        >
                                            {PATCH_CHANGE[patch.operation].label}
                                            {!patch.enabled && ' · Off'}
                                        </DotLabel>
                                    )}
                                </button>
                                {/* On touch screens files have only the menu, which deletes too. */}
                                <Button
                                    variant="ghost"
                                    size="icon-xs"
                                    aria-label={action}
                                    title={action}
                                    onClick={() => (row.folder ? onNew(row) : onDelete(row.path))}
                                    className={cn(
                                        'shrink-0 text-muted-foreground',
                                        ON_HOVER,
                                        row.folder && ON_TOUCH,
                                        !row.folder && !deleted && 'hover:text-destructive',
                                    )}
                                >
                                    {row.folder ? <FilePlus /> : deleted ? <Undo2 /> : <Trash2 />}
                                </Button>
                                {!row.folder && <FileMenuButton path={row.path} onMenu={onMenu} />}
                            </div>
                        );
                    })}
                </div>
            </div>
        </div>
    );
}
