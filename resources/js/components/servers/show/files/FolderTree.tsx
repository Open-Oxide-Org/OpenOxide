import { ChevronRight, HardDrive, Loader2 } from 'lucide-react';
import { memo, useEffect, useMemo } from 'react';
import { revealScrollbar } from '../../../../lib/revealScrollbar';
import { cn } from '../../../../lib/utils';
import { type DirectoryListing, isFolder, joinPath } from './api';
import { FolderGlyph } from './glyphs';
import { useRowWindow } from './useRowWindow';

const ROW = 28;
const INDENT = 14;

interface TreeProps {
    listings: Record<string, DirectoryListing | undefined>;
    expanded: Set<string>;
    loading: Set<string>;
    current: string;
    showHidden: boolean;
    onToggle: (path: string, open: boolean) => void;
    onOpen: (path: string) => void;
}

interface Branch {
    path: string;
    label: string;
    depth: number;
    /** Listed, and found to hold no folders. */
    leaf: boolean;
}

/** Every folder on show, top to bottom, so that only the ones in view need mounting. */
function flatten({ listings, expanded, showHidden }: Pick<TreeProps, 'listings' | 'expanded' | 'showHidden'>) {
    const branches: Branch[] = [];
    const inside = (path: string) =>
        listings[path]?.entries.filter(
            (child) => child.usable && isFolder(child) && (showHidden || !child.name.startsWith('.')),
        );
    const walk = (path: string, label: string, depth: number) => {
        const open = expanded.has(path);
        // Closed branches are not looked into: a folder can hold thousands of files.
        const children = open ? inside(path) : undefined;
        branches.push({ path, label, depth, leaf: children?.length === 0 });
        children?.forEach((child) => walk(joinPath(path, child.name), child.name, depth + 1));
    };
    walk('/', '/', 0);
    return branches;
}

/** Folders only; each one is asked for when it is first expanded. */
export const FolderTree = memo(function FolderTree({
    listings,
    expanded,
    loading,
    current,
    showHidden,
    onToggle,
    onOpen,
}: TreeProps) {
    const branches = useMemo(() => flatten({ listings, expanded, showHidden }), [listings, expanded, showHidden]);
    const { scroller, rows, focus } = useRowWindow(branches.length, ROW);
    const at = branches.findIndex((branch) => branch.path === current);
    const shown = at >= 0;

    // Only a move to another folder scrolls the tree; expanding a branch leaves it where it is.
    useEffect(() => {
        const element = scroller.current;
        if (!element || !shown) return;
        const top = at * ROW;
        if (top < element.scrollTop || top + ROW > element.scrollTop + element.clientHeight)
            element.scrollTop = top - element.clientHeight / 2;
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [current, shown]);

    return (
        <div
            ref={scroller}
            onScroll={revealScrollbar}
            className="scrollbar-while-scrolling min-h-0 flex-1 overflow-y-auto p-2"
        >
            <div
                role="tree"
                aria-label="Folders"
                className="relative"
                style={{ height: branches.length * ROW }}
                {...focus}
            >
                {rows.map((row) => {
                    const { path, label, depth, leaf } = branches[row];
                    return (
                        <TreeRow
                            key={path}
                            row={row}
                            path={path}
                            label={label}
                            depth={depth}
                            leaf={leaf}
                            open={expanded.has(path)}
                            // Refreshing a folder already on show would only blink its chevron.
                            loading={loading.has(path) && !listings[path]}
                            active={path === current}
                            onToggle={onToggle}
                            onOpen={onOpen}
                        />
                    );
                })}
            </div>
        </div>
    );
});

const TreeRow = memo(function TreeRow({
    row,
    path,
    label,
    depth,
    leaf,
    open,
    loading,
    active,
    onToggle,
    onOpen,
}: Branch & { row: number; open: boolean; loading: boolean; active: boolean } & Pick<
        TreeProps,
        'onToggle' | 'onOpen'
    >) {
    return (
        <div
            role="treeitem"
            aria-level={depth + 1}
            aria-expanded={leaf ? undefined : open}
            aria-selected={active}
            data-row={row}
            style={{ top: row * ROW, height: ROW, paddingLeft: depth * INDENT }}
            className="group/row absolute inset-x-0 flex items-center text-[12.5px]"
        >
            <span
                aria-hidden
                className={cn(
                    'absolute inset-x-0 inset-y-px rounded-md transition-colors',
                    active ? 'bg-muted' : 'group-hover/row:bg-muted/70',
                )}
            />
            {/* One line per level, under the chevron of the folder it belongs to. */}
            <span
                aria-hidden
                className="absolute inset-y-0 left-2.5 bg-[linear-gradient(to_right,var(--border)_1px,transparent_1px)]"
                style={{ width: depth * INDENT, backgroundSize: `${INDENT}px 100%` }}
            />
            <button
                type="button"
                aria-label={open ? `Collapse ${label}` : `Expand ${label}`}
                onClick={() => onToggle(path, !open)}
                className={cn(
                    'relative grid h-full w-5 shrink-0 cursor-pointer place-items-center rounded text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset',
                    leaf && !loading && 'invisible',
                )}
            >
                {loading ? (
                    <Loader2 className="size-3 animate-spin" />
                ) : (
                    <ChevronRight
                        className={cn('size-3 transition-transform duration-150 ease-out', open && 'rotate-90')}
                    />
                )}
            </button>
            <button
                type="button"
                title={path}
                onClick={() => onOpen(path)}
                className={cn(
                    'relative flex h-full min-w-0 flex-1 cursor-pointer items-center gap-2 rounded pr-2 pl-0.5 text-left transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset',
                    active ? 'font-medium text-foreground' : 'text-foreground/75 group-hover/row:text-foreground',
                )}
            >
                {depth === 0 ? (
                    <HardDrive aria-hidden strokeWidth={1.75} className="size-4 shrink-0 text-muted-foreground" />
                ) : (
                    <FolderGlyph open={open && !leaf} className="h-[13px] w-4" />
                )}
                <span className="truncate">{label}</span>
            </button>
        </div>
    );
});
