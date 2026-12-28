import { Eye, EyeOff, FilePlus, MoreVertical, PencilLine, RotateCcw, Trash2, Undo2 } from 'lucide-react';
import { type MouseEvent, useRef } from 'react';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator } from '../ui/dropdown';
import type { ServicePatchItem } from './patches';

/** The row a menu was asked for on, and where. */
export interface FileMenuTarget {
    path: string;
    folder: boolean;
    x: number;
    y: number;
}

export type OpenFileMenu = (target: FileMenuTarget) => void;

/** For `onContextMenu` on a row. */
export const fileMenuAt = (path: string, folder: boolean, onMenu: OpenFileMenu) => (event: MouseEvent) => {
    event.preventDefault();
    onMenu({ path, folder, x: event.clientX, y: event.clientY });
};

/** Out of the way until its `group` row is hovered or holds the focus. */
export const ON_HOVER = 'hidden group-focus-within:flex group-hover:flex';
export const ON_TOUCH = 'pointer-coarse:flex';

/** Hidden until its `group` row is hovered or focused; always there on touch screens. */
export function FileMenuButton({ path, onMenu }: { path: string; onMenu: OpenFileMenu }) {
    return (
        <Button
            variant="ghost"
            size="icon-xs"
            aria-haspopup="menu"
            aria-label={`Actions for ${path}`}
            title="Actions"
            onClick={(event) => {
                const { left, bottom } = event.currentTarget.getBoundingClientRect();
                onMenu({ path, folder: false, x: left, y: bottom + 4 });
            }}
            className={cn('shrink-0 text-muted-foreground', ON_HOVER, ON_TOUCH)}
        >
            <MoreVertical />
        </Button>
    );
}

/** The one menu every file and folder shares. */
export function PatchFileMenu({
    target,
    open,
    patch,
    deleted,
    unsaved,
    onOpenChange,
    onNew,
    onRename,
    onToggle,
    onDiscard,
    onRevert,
    onDelete,
    onRestore,
}: {
    target: FileMenuTarget | null;
    open: boolean;
    patch: ServicePatchItem | undefined;
    /** By its patch, or marked so in the editor. */
    deleted: boolean;
    /** The editor holds changes to this file. */
    unsaved: boolean;
    onOpenChange: (open: boolean) => void;
    onNew: () => void;
    onRename: () => void;
    onToggle: (patch: ServicePatchItem, enabled: boolean) => void;
    onDiscard: () => void;
    onRevert: (patch: ServicePatchItem) => void;
    onDelete: () => void;
    onRestore: () => void;
}) {
    // The name field closes when it loses focus, which the menu holds until it is gone.
    const renames = useRef(false);

    return (
        <DropdownMenu
            open={open}
            onOpenChange={onOpenChange}
            onOpenChangeComplete={(open) => {
                if (!open && renames.current) onRename();
                renames.current = false;
            }}
        >
            <DropdownMenuContent
                anchor={target ? { getBoundingClientRect: () => new DOMRect(target.x, target.y, 0, 0) } : undefined}
                // The editor an item opens takes the focus.
                finalFocus={false}
                className="min-w-40"
            >
                <DropdownMenuItem onClick={onNew}>
                    <FilePlus /> New file here
                </DropdownMenuItem>
                {target && !target.folder && (
                    <>
                        {/* A switched-off patch leaves the repository's own file, which this would not rename. */}
                        {!deleted && (patch?.enabled !== false || patch.operation === 'create') && (
                            <DropdownMenuItem
                                disabled={unsaved}
                                title={unsaved ? 'Save or discard your changes first' : undefined}
                                onClick={() => {
                                    renames.current = true;
                                }}
                            >
                                <PencilLine /> Rename
                            </DropdownMenuItem>
                        )}
                        <DropdownMenuSeparator />
                        {patch && (
                            <DropdownMenuItem onClick={() => onToggle(patch, !patch.enabled)}>
                                {patch.enabled ? <EyeOff /> : <Eye />}
                                {patch.enabled ? 'Disable patch' : 'Enable patch'}
                            </DropdownMenuItem>
                        )}
                        {unsaved && !deleted && (
                            <DropdownMenuItem onClick={onDiscard}>
                                <RotateCcw /> Discard changes
                            </DropdownMenuItem>
                        )}
                        {patch?.operation === 'update' && !deleted && (
                            <DropdownMenuItem onClick={() => onRevert(patch)}>
                                <Undo2 /> Revert to repository file
                            </DropdownMenuItem>
                        )}
                        {deleted ? (
                            <DropdownMenuItem onClick={onRestore}>
                                <Undo2 /> Restore file
                            </DropdownMenuItem>
                        ) : (
                            <DropdownMenuItem variant="destructive" onClick={onDelete}>
                                <Trash2 /> Delete file
                            </DropdownMenuItem>
                        )}
                    </>
                )}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
