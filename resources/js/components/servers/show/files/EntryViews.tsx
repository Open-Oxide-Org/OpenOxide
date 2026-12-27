import { MoreHorizontal } from 'lucide-react';
import { Fragment, memo, type MouseEvent, useLayoutEffect, useState } from 'react';
import { cn } from '../../../../lib/utils';
import { DataTable, RowAction, Td, Th, Tr } from '../../../ui/table';
import { type FileEntry, isFolder, isOpenable } from './api';
import { EntryGlyph, EntryIcon } from './glyphs';
import { formatModified, formatSize } from './present';
import { useRowWindow } from './useRowWindow';

/** Where a menu opens: the button that asked for it, or the pointer. */
export type MenuAnchor = Element | { getBoundingClientRect: () => DOMRect };

interface Actions {
    onOpen: (entry: FileEntry) => void;
    onMenu: (entry: FileEntry, anchor: MenuAnchor) => void;
}

interface ViewProps extends Actions {
    entries: FileEntry[];
    /** The entry whose menu is open. */
    menuEntry: FileEntry | null;
}

interface EntryProps extends Actions {
    entry: FileEntry;
    menuOpen: boolean;
}

const LIST_ROW = 36;
const TILE_HEIGHT = 132;
const TILE_MIN_WIDTH = 144;
const TILE_GAP = 4;

const contextMenu = (entry: FileEntry, onMenu: Actions['onMenu']) => (event: MouseEvent) => {
    event.preventDefault();
    const { clientX, clientY } = event;
    onMenu(entry, { getBoundingClientRect: () => new DOMRect(clientX, clientY, 0, 0) });
};

const linkTarget = (entry: FileEntry) => `→ ${entry.link_target ?? ''}`;

/** The caption under a tile. A folder needs none. */
const describe = (entry: FileEntry) => {
    if (!entry.usable) return 'Name is not UTF-8';
    if (entry.type === 'symlink') return linkTarget(entry);
    if (entry.type === 'other') return 'Special file';
    return isFolder(entry) ? null : formatSize(entry.size);
};

/** A plain button: the one menu is mounted by the section, not by each entry. */
function MenuButton({ entry, menuOpen, onMenu, className }: Omit<EntryProps, 'onOpen'> & { className: string }) {
    return (
        <RowAction
            label={`${entry.name} actions`}
            title="Actions"
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            disabled={!entry.usable}
            onClick={(event) => {
                event.stopPropagation();
                onMenu(entry, event.currentTarget);
            }}
        >
            <MoreHorizontal
                className={cn(
                    'size-4 opacity-0 transition-opacity in-focus-visible:opacity-100 pointer-coarse:opacity-100',
                    menuOpen && 'opacity-100',
                    className,
                )}
            />
        </RowAction>
    );
}

const EntryTile = memo(function EntryTile({ entry, menuOpen, onOpen, onMenu }: EntryProps) {
    const openable = isOpenable(entry);
    const caption = describe(entry);
    return (
        <div onContextMenu={contextMenu(entry, onMenu)} className="group relative h-full">
            <button
                type="button"
                disabled={!openable}
                onClick={() => onOpen(entry)}
                title={caption ? `${entry.name}\n${caption}` : entry.name}
                className={cn(
                    'flex size-full flex-col items-center rounded-xl px-2.5 pt-3 text-center transition-colors outline-none group-hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset',
                    menuOpen && 'bg-muted/60',
                    openable ? 'cursor-pointer' : 'opacity-60',
                )}
            >
                <EntryGlyph entry={entry} />
                <span className="mt-2.5 line-clamp-2 max-w-full text-[13px]/[17px] font-medium wrap-anywhere text-foreground">
                    {entry.name}
                </span>
                {caption && (
                    <span className="mt-0.5 max-w-full truncate text-[11px]/4 text-muted-foreground tabular-nums">
                        {caption}
                    </span>
                )}
            </button>
            <span className="absolute top-1 right-1">
                <MenuButton entry={entry} menuOpen={menuOpen} onMenu={onMenu} className="group-hover:opacity-100" />
            </span>
        </div>
    );
});

export const EntryGrid = memo(function EntryGrid({ entries, menuEntry, onOpen, onMenu }: ViewProps) {
    const [columns, setColumns] = useState(0);
    const count = columns > 0 ? Math.ceil(entries.length / columns) : 0;
    const pitch = TILE_HEIGHT + TILE_GAP;
    const { scroller, rows, focus } = useRowWindow(count, pitch);

    useLayoutEffect(() => {
        const element = scroller.current!;
        const measure = () => {
            const { paddingLeft, paddingRight } = getComputedStyle(element);
            if (element.clientWidth === 0) return;
            const width = element.clientWidth - parseFloat(paddingLeft) - parseFloat(paddingRight);
            setColumns(Math.max(2, Math.floor((width + TILE_GAP) / (TILE_MIN_WIDTH + TILE_GAP))));
        };
        measure();
        const observer = new ResizeObserver(measure);
        observer.observe(element);
        return () => observer.disconnect();
    }, [scroller]);

    return (
        <div ref={scroller} data-testid="file-scroll" className="min-h-0 flex-1 overflow-y-auto p-3">
            <div
                role="list"
                aria-label="Files"
                className="relative"
                style={{ height: Math.max(0, count * pitch - TILE_GAP) }}
                {...focus}
            >
                {rows.map((row) => (
                    <div
                        key={row}
                        role="presentation"
                        data-row={row}
                        className="absolute inset-x-0 grid"
                        style={{
                            top: row * pitch,
                            height: TILE_HEIGHT,
                            gap: TILE_GAP,
                            gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
                        }}
                    >
                        {entries.slice(row * columns, (row + 1) * columns).map((entry, index) => (
                            <div key={index} role="listitem" className="min-w-0">
                                <EntryTile
                                    entry={entry}
                                    menuOpen={entry === menuEntry}
                                    onOpen={onOpen}
                                    onMenu={onMenu}
                                />
                            </div>
                        ))}
                    </div>
                ))}
            </div>
        </div>
    );
});

const cell = 'py-0!';

const EntryRow = memo(function EntryRow({
    entry,
    row,
    menuOpen,
    permissions,
    onOpen,
    onMenu,
}: EntryProps & { row: number; permissions: boolean }) {
    const openable = isOpenable(entry);
    return (
        <Tr
            row={row}
            selected={menuOpen || undefined}
            onClick={openable ? () => onOpen(entry) : undefined}
            onContextMenu={contextMenu(entry, onMenu)}
        >
            <Td first height={LIST_ROW} className={cell}>
                <button
                    type="button"
                    disabled={!openable}
                    className={cn(
                        'flex max-w-full min-w-0 items-center gap-2.5 rounded text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                        openable ? 'cursor-pointer' : 'opacity-60',
                    )}
                >
                    <EntryIcon entry={entry} />
                    <span title={entry.name} className="truncate text-foreground">
                        {entry.name}
                    </span>
                    {entry.type === 'symlink' && (
                        <span className="truncate text-xs text-muted-foreground">{linkTarget(entry)}</span>
                    )}
                </button>
            </Td>
            <Td height={LIST_ROW} muted className={`${cell} text-xs @max-xl:hidden`}>
                {isFolder(entry) ? '—' : formatSize(entry.size)}
            </Td>
            {permissions && (
                <Td height={LIST_ROW} muted mono className={`${cell} @max-3xl:hidden`}>
                    <span className="truncate">
                        {entry.mode} {entry.owner}:{entry.group}
                    </span>
                </Td>
            )}
            <Td height={LIST_ROW} muted className={`${cell} text-xs @max-2xl:hidden`}>
                {formatModified(entry.modified)}
            </Td>
            <Td height={LIST_ROW} align="right" className={cell}>
                <MenuButton entry={entry} menuOpen={menuOpen} onMenu={onMenu} className="group-hover/row:opacity-100" />
            </Td>
        </Tr>
    );
});

const head = (permissions: boolean) => (
    <>
        <Th first>Name</Th>
        <Th width={100} className="@max-xl:hidden">
            Size
        </Th>
        {permissions && (
            <Th width={190} className="@max-3xl:hidden">
                Permissions
            </Th>
        )}
        <Th width={180} className="@max-2xl:hidden">
            Modified
        </Th>
        <Th width={64} align="right">
            Actions
        </Th>
    </>
);

const Spacer = ({ rows, height, columns }: { rows: number; height: number; columns: number }) =>
    rows > 0 && (
        <tr aria-hidden>
            <td colSpan={columns} className="p-0" style={{ height: rows * height }} />
        </tr>
    );

export const EntryTable = memo(function EntryTable({
    entries,
    menuEntry,
    permissions,
    onOpen,
    onMenu,
}: ViewProps & { permissions: boolean }) {
    const columns = permissions ? 5 : 4;
    // The hairline under a row is a device pixel, so its full height is only known once drawn.
    const [height, setHeight] = useState(LIST_ROW + 1);
    const { scroller, rows, focus } = useRowWindow(entries.length, height);

    useLayoutEffect(() => {
        const drawn = scroller.current?.querySelector('[data-row]')?.getBoundingClientRect().height;
        if (drawn && Math.abs(drawn - height) > 0.01) setHeight(drawn);
    });

    return (
        <div className="flex min-h-0 flex-1 flex-col" {...focus}>
            <DataTable
                storageKey={permissions ? 'server-files' : 'bucket-files'}
                minWidth={300}
                head={head(permissions)}
                scrollRef={scroller}
                className="rounded-none! border-0! bg-transparent!"
            >
                {rows.map((row, index) => (
                    <Fragment key={row}>
                        <Spacer rows={row - (index > 0 ? rows[index - 1] + 1 : 0)} height={height} columns={columns} />
                        <EntryRow
                            entry={entries[row]}
                            row={row}
                            menuOpen={entries[row] === menuEntry}
                            permissions={permissions}
                            onOpen={onOpen}
                            onMenu={onMenu}
                        />
                    </Fragment>
                ))}
                <Spacer rows={entries.length - 1 - (rows.at(-1) ?? -1)} height={height} columns={columns} />
            </DataTable>
        </div>
    );
});
