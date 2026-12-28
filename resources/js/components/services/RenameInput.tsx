import { useCallback, useId, useState } from 'react';
import { errorMessage } from '../../lib/errorMessage';
import { cn } from '../../lib/utils';
import { FileTypeIcon } from '../shared/FileTypeIcon';

export interface Renaming {
    path: string;
    /** Why the file cannot have this name. */
    check: (name: string) => string | null;
    /** Rejects with what went wrong. */
    onRename: (name: string) => Promise<void>;
    onClose: () => void;
}

/** Takes the place of a file's row: Enter renames, Escape or leaving it does not. */
export function RenameInput({ path, check, onRename, onClose }: Renaming) {
    const current = path.slice(path.lastIndexOf('/') + 1);
    const [name, setName] = useState(current);
    const [failure, setFailure] = useState<string | null>(null);
    const [busy, setBusy] = useState(false);
    const errorId = useId();
    const error = failure ?? check(name);

    const start = useCallback((input: HTMLInputElement | null) => {
        if (!input) return;
        input.focus();
        // The extension usually stays.
        const dot = input.value.lastIndexOf('.');
        input.setSelectionRange(0, dot > 0 ? dot : input.value.length);
    }, []);
    const reveal = useCallback((message: HTMLElement | null) => message?.scrollIntoView({ block: 'nearest' }), []);

    const submit = async () => {
        if (busy || check(name)) return;
        if (name === current) return onClose();
        setBusy(true);
        setFailure(null);
        try {
            await onRename(name);
        } catch (reason) {
            setFailure(errorMessage(reason));
            setBusy(false);
        }
    };

    return (
        <span
            // The browser's own menu, for pasting.
            onContextMenu={(event) => event.stopPropagation()}
            className="relative flex min-w-0 flex-1 items-center gap-1.5"
        >
            <FileTypeIcon path={name} className={cn(busy && 'animate-pulse')} />
            <input
                ref={start}
                value={name}
                readOnly={busy}
                aria-label={`New name for ${path}`}
                aria-invalid={error !== null}
                aria-describedby={error ? errorId : undefined}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
                onChange={(event) => {
                    setName(event.target.value);
                    setFailure(null);
                }}
                onKeyDown={(event) => {
                    if (event.nativeEvent.isComposing) return;
                    if (event.key === 'Enter') void submit();
                    if (event.key === 'Escape' && !busy) {
                        event.preventDefault();
                        onClose();
                    }
                }}
                onBlur={() => !busy && onClose()}
                className={cn(
                    'h-6 min-w-0 flex-1 rounded-md border bg-background px-1.5 text-[13px] font-normal text-foreground outline-none',
                    error ? 'border-destructive' : 'border-ring',
                    busy && 'opacity-60',
                )}
            />
            {error && (
                <span
                    ref={reveal}
                    id={errorId}
                    role="alert"
                    className="absolute top-full right-0 left-5.5 z-10 mt-1 rounded-md border border-destructive/40 bg-popover px-2 py-1 text-[11px] leading-4 font-normal break-words text-destructive shadow-md"
                >
                    {error}
                </span>
            )}
        </span>
    );
}
