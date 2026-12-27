import { Download, File, FileWarning, Music } from 'lucide-react';
import { type ReactNode, useState } from 'react';
import { Button } from '../../../ui/button';
import type { PreviewKind } from './preview';
import { formatSize } from './present';

/** What is shown when a file cannot be: its name, size and a way to get it. */
export function DownloadOnly({
    name,
    size,
    hint,
    broken = false,
    onDownload,
}: {
    name: string;
    size: number;
    hint: string;
    broken?: boolean;
    onDownload: () => void;
}) {
    const Icon = broken ? FileWarning : File;
    return (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 p-6 text-center">
            <Icon aria-hidden className="size-10 text-muted-foreground" strokeWidth={1.25} />
            <div className="min-w-0 max-w-full">
                <p className="text-sm font-medium break-all text-foreground">{name}</p>
                <p className="mt-0.5 text-xs text-muted-foreground tabular-nums">{formatSize(size)}</p>
            </div>
            <p className="max-w-sm text-xs text-muted-foreground">{hint}</p>
            <Button variant="outline" size="sm" onClick={onDownload}>
                <Download />
                Download
            </Button>
        </div>
    );
}

const Stage = ({ children }: { children: ReactNode }) => (
    <div className="flex min-h-48 flex-1 items-center justify-center overflow-hidden p-3">{children}</div>
);

/** The most the Quick Look window leaves a picture or a film. */
const fit = 'max-h-[calc(82dvh-4.5rem)] max-w-[calc(min(90vw,100dvw-1.5rem)-1.5rem)]';

const checkerboard = 'bg-[repeating-conic-gradient(var(--muted)_0_25%,transparent_0_50%)] bg-size-[16px_16px]';

/** `src` is an `inline=1` address. SVG is only ever an `<img>`, which runs none of its scripts. */
export function FilePreview({
    kind,
    src,
    name,
    size,
    onDownload,
}: {
    kind: PreviewKind;
    src: string;
    name: string;
    size: number;
    onDownload: () => void;
}) {
    const [failed, setFailed] = useState(false);
    const fail = () => setFailed(true);

    if (failed) {
        return (
            <DownloadOnly
                broken
                name={name}
                size={size}
                hint="The browser could not show this file. Download it instead."
                onDownload={onDownload}
            />
        );
    }
    if (kind === 'pdf') {
        return (
            <iframe
                src={src}
                title={name}
                className="h-[calc(82dvh-2.75rem)] w-[min(90vw,56rem)] max-w-full border-0"
            />
        );
    }
    if (kind === 'audio') {
        return (
            <Stage>
                <div className="flex w-[min(28rem,calc(90vw-3rem))] flex-col items-center gap-3 rounded-xl border border-border/60 bg-muted/30 p-5">
                    <Music aria-hidden className="size-8 text-muted-foreground" strokeWidth={1.25} />
                    <p className="max-w-full truncate text-sm font-medium">{name}</p>
                    <audio controls preload="metadata" src={src} onError={fail} className="w-full" />
                </div>
            </Stage>
        );
    }
    if (kind === 'video') {
        return (
            <Stage>
                <video
                    controls
                    preload="metadata"
                    src={src}
                    onError={fail}
                    className={`${fit} rounded-lg bg-black shadow-md`}
                />
            </Stage>
        );
    }
    return (
        <Stage>
            {/* A vector without a size of its own would otherwise draw at nothing. */}
            <img
                src={src}
                alt={name}
                onError={fail}
                className={`${fit} rounded-lg object-contain shadow-md ${kind === 'svg' ? 'min-h-48 min-w-48' : ''} ${checkerboard}`}
            />
        </Stage>
    );
}
