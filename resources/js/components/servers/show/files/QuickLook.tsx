import { Dialog } from '@base-ui/react/dialog';
import { ChevronLeft, ChevronRight, CodeXml, Download, FileText, X } from 'lucide-react';
import { type KeyboardEvent, useRef } from 'react';
import { useRetained } from '../../../../hooks/useRetained';
import { toast } from '../../../../lib/toast';
import { cn } from '../../../../lib/utils';
import { Button } from '../../../ui/button';
import { baseName, type FilesApi } from './api';
import { DownloadOnly, FilePreview } from './FilePreview';
import { type PreviewKind, previewLimit } from './preview';
import { formatSize } from './present';

export interface PreviewItem {
    path: string;
    kind: PreviewKind;
    size: number;
    modified: number;
}

const arrow =
    'absolute inset-y-0 z-10 my-auto rounded-full border border-border/60 bg-popover/85 opacity-0 shadow-lg backdrop-blur-sm group-hover:opacity-100 focus-visible:opacity-100 [@media(hover:none)]:opacity-100';

/** Media in a floating window, as macOS Quick Look does it. Open while `item` is set. */
export function QuickLook({
    api,
    item,
    items,
    onShow,
    onClose,
    onEditSource,
}: {
    api: FilesApi;
    item: PreviewItem | null;
    /** What the arrow keys step through: the previewable files of the folder, in the order listed. */
    items: PreviewItem[];
    onShow: (path: string) => void;
    onClose: () => void;
    onEditSource: (path: string) => void;
}) {
    // Kept so the window still has its content while it fades out.
    const shown = useRetained(item);
    const popup = useRef<HTMLDivElement>(null);
    const at = items.findIndex((other) => other.path === shown?.path);
    const step = (by: number) => {
        if (items.length < 2 || at < 0) return;
        onShow(items[(at + by + items.length) % items.length].path);
        // The button pressed may be replaced along with the content.
        popup.current?.focus();
    };

    const keys = (event: KeyboardEvent) => {
        const target = event.target as HTMLElement;
        // A player uses the arrows and Space itself.
        if (event.defaultPrevented || target.closest('video, audio')) return;
        if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
            event.preventDefault();
            step(event.key === 'ArrowLeft' ? -1 : 1);
        } else if (event.key === ' ' && !target.closest('button')) {
            event.preventDefault();
            onClose();
        }
    };

    return (
        <Dialog.Root open={item !== null} onOpenChange={(open) => !open && onClose()}>
            <Dialog.Portal>
                <Dialog.Backdrop className="fixed inset-0 z-50 bg-black/40 backdrop-blur-md transition-opacity duration-200 ease-[cubic-bezier(0.32,0.72,0,1)] data-ending-style:opacity-0 data-starting-style:opacity-0 motion-reduce:transition-none dark:bg-black/65" />
                <Dialog.Popup
                    ref={popup}
                    initialFocus={popup}
                    onKeyDown={keys}
                    className="fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-1.5rem)] w-max max-w-[min(90vw,calc(100%-1.5rem))] min-w-[min(90vw,26rem)] -translate-x-1/2 -translate-y-1/2 flex-col overflow-hidden rounded-2xl border border-border/70 bg-popover text-popover-foreground shadow-2xl outline-none transition-[opacity,scale] duration-200 ease-[cubic-bezier(0.32,0.72,0,1)] data-ending-style:scale-95 data-ending-style:opacity-0 data-starting-style:scale-95 data-starting-style:opacity-0 motion-reduce:transition-none"
                >
                    {shown && (
                        <>
                            <div className="flex h-11 shrink-0 items-center gap-2.5 border-b border-border/60 bg-muted/40 pr-2 pl-3.5">
                                <FileText aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                                {/* Takes what is left, so a long name never widens the window. */}
                                <div className="flex w-0 min-w-0 flex-1 items-baseline gap-2">
                                    <Dialog.Title title={shown.path} className="truncate text-sm font-medium">
                                        {baseName(shown.path)}
                                    </Dialog.Title>
                                    <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">
                                        {formatSize(shown.size)}
                                    </span>
                                </div>
                                <div className="flex shrink-0 items-center gap-0.5">
                                    {shown.kind === 'svg' && (
                                        <Button
                                            variant="ghost"
                                            size="icon-sm"
                                            aria-label="Edit source"
                                            title="Edit source"
                                            onClick={() => onEditSource(shown.path)}
                                        >
                                            <CodeXml />
                                        </Button>
                                    )}
                                    <Button
                                        variant="ghost"
                                        size="icon-sm"
                                        aria-label="Download"
                                        title="Download"
                                        onClick={() => download(api, shown.path)}
                                    >
                                        <Download />
                                    </Button>
                                    <Button
                                        variant="ghost"
                                        size="icon-sm"
                                        aria-label="Close"
                                        title="Close (Esc)"
                                        onClick={onClose}
                                    >
                                        <X />
                                    </Button>
                                </div>
                            </div>
                            <div className="group relative flex min-h-0 flex-col">
                                {shown.size > previewLimit(shown.kind, api.streamed) ? (
                                    <DownloadOnly
                                        name={baseName(shown.path)}
                                        size={shown.size}
                                        hint="This file is too large to preview. Download it instead."
                                        onDownload={() => download(api, shown.path)}
                                    />
                                ) : (
                                    <FilePreview
                                        // A saved file has a new address, so the old one is not shown again.
                                        key={`${shown.path}:${shown.modified}:${shown.size}`}
                                        kind={shown.kind}
                                        src={`${api.previewUrl(shown.path)}&v=${shown.modified}-${shown.size}`}
                                        name={baseName(shown.path)}
                                        size={shown.size}
                                        onDownload={() => download(api, shown.path)}
                                    />
                                )}
                                {items.length > 1 && (
                                    <>
                                        <Button
                                            variant="ghost"
                                            size="icon-sm"
                                            aria-label="Previous file"
                                            title="Previous (←)"
                                            className={cn(arrow, 'left-2')}
                                            onClick={() => step(-1)}
                                        >
                                            <ChevronLeft />
                                        </Button>
                                        <Button
                                            variant="ghost"
                                            size="icon-sm"
                                            aria-label="Next file"
                                            title="Next (→)"
                                            className={cn(arrow, 'right-2')}
                                            onClick={() => step(1)}
                                        >
                                            <ChevronRight />
                                        </Button>
                                    </>
                                )}
                            </div>
                        </>
                    )}
                </Dialog.Popup>
            </Dialog.Portal>
        </Dialog.Root>
    );
}

const download = (api: FilesApi, path: string) =>
    void api.download(path).catch((failure: Error) => toast.error(failure.message));
