import { Copy, Download, FolderOpen, Pencil, Trash2 } from 'lucide-react';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator } from '../../../ui/dropdown';
import { type FileEntry, isFolder, isOpenable } from './api';
import type { MenuAnchor } from './EntryViews';

export interface MenuTarget {
    entry: FileEntry;
    anchor: MenuAnchor;
}

/** The one menu every entry shares. */
export function EntryMenu({
    target,
    open,
    onOpenChange,
    onOpen,
    onDownload,
    onCopyPath,
    onRename,
    onDelete,
}: {
    target: MenuTarget | null;
    open: boolean;
    onOpenChange: (open: boolean) => void;
    onOpen: (entry: FileEntry) => void;
    onDownload: (entry: FileEntry) => void;
    onCopyPath: (entry: FileEntry) => void;
    onRename: (entry: FileEntry) => void;
    onDelete: (entry: FileEntry) => void;
}) {
    const entry = target?.entry;
    return (
        <DropdownMenu open={open} onOpenChange={onOpenChange}>
            <DropdownMenuContent anchor={target?.anchor} align="start" className="min-w-40">
                {entry && (
                    <>
                        {isOpenable(entry) && (
                            <DropdownMenuItem onClick={() => onOpen(entry)}>
                                <FolderOpen />
                                Open
                            </DropdownMenuItem>
                        )}
                        {isOpenable(entry) && !isFolder(entry) && (
                            <DropdownMenuItem onClick={() => onDownload(entry)}>
                                <Download />
                                Download
                            </DropdownMenuItem>
                        )}
                        <DropdownMenuItem onClick={() => onCopyPath(entry)}>
                            <Copy />
                            Copy path
                        </DropdownMenuItem>
                        {entry.removable && (
                            <>
                                <DropdownMenuItem onClick={() => onRename(entry)}>
                                    <Pencil />
                                    Rename
                                </DropdownMenuItem>
                                <DropdownMenuSeparator />
                                <DropdownMenuItem variant="destructive" onClick={() => onDelete(entry)}>
                                    <Trash2 />
                                    Delete
                                </DropdownMenuItem>
                            </>
                        )}
                    </>
                )}
            </DropdownMenuContent>
        </DropdownMenu>
    );
}
