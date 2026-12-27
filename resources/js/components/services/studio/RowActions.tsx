/**
 * What can be done with rows, always in the same order at the right of the Data toolbar. Buttons are
 * disabled rather than removed, so nothing shifts under the pointer; only the selection comes and goes,
 * and it grows leftwards.
 */
import { Copy, FileSpreadsheet, FileText, MoreHorizontal, Plus, SquareCode, Trash2, X } from 'lucide-react';
import type { ComponentProps, ReactNode } from 'react';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../../ui/dropdown';

const quiet = 'text-muted-foreground [&_svg]:size-3.5';

/** The wrapper keeps the title readable while the button is disabled, which is when it matters. */
export function ActionButton({
    label,
    className,
    children,
    ...props
}: ComponentProps<typeof Button> & { label: string; children: ReactNode }) {
    return (
        <span className="flex shrink-0" title={label}>
            <Button variant="ghost" size="icon-sm" className={cn(quiet, className)} aria-label={label} {...props}>
                {children}
            </Button>
        </span>
    );
}

export interface RowSelection {
    count: number;
    onClear: () => void;
    onCopyJson: () => void;
    /** SQL engines only. */
    onCopyInsert?: () => void;
    onExport: (format: 'csv' | 'json') => void;
}

export function SelectionActions({ selection }: { selection: RowSelection }) {
    const { count, onClear, onCopyJson, onCopyInsert, onExport } = selection;
    return (
        <div role="region" aria-label="Selected rows" className="flex shrink-0 items-center">
            <span role="status" className="pr-0.5 text-xs font-medium whitespace-nowrap text-foreground tabular-nums">
                {count}
                <span className="@max-lg/data:sr-only"> selected</span>
            </span>
            <DropdownMenu>
                <DropdownMenuTrigger
                    render={
                        <Button
                            variant="ghost"
                            size="icon-sm"
                            className={quiet}
                            aria-label="Selected row actions"
                            title="Copy or export selected rows"
                        >
                            <MoreHorizontal />
                        </Button>
                    }
                />
                <DropdownMenuContent align="end" className="min-w-44">
                    <DropdownMenuItem onClick={onCopyJson}>
                        <Copy />
                        Copy JSON
                    </DropdownMenuItem>
                    {onCopyInsert && (
                        <DropdownMenuItem onClick={onCopyInsert}>
                            <SquareCode />
                            Copy INSERT
                        </DropdownMenuItem>
                    )}
                    <DropdownMenuItem onClick={() => onExport('csv')}>
                        <FileSpreadsheet />
                        Export CSV
                    </DropdownMenuItem>
                    <DropdownMenuItem onClick={() => onExport('json')}>
                        <FileText />
                        Export JSON
                    </DropdownMenuItem>
                </DropdownMenuContent>
            </DropdownMenu>
            <ActionButton label="Clear selection" onClick={onClear}>
                <X />
            </ActionButton>
        </div>
    );
}

export function RowActions({
    insert,
    remove,
}: {
    /** `why` says what stops it. */
    insert: { why: string | null; run: () => void };
    remove: { why: string | null; count: number; run: () => void };
}) {
    const label = remove.count > 1 ? `Delete ${remove.count} rows` : 'Delete row';
    return (
        <>
            <ActionButton label={insert.why ?? 'Insert row'} disabled={insert.why !== null} onClick={insert.run}>
                <Plus />
            </ActionButton>
            <ActionButton
                label={remove.why ?? `${label} (Ctrl/⌘ + Backspace)`}
                disabled={remove.why !== null}
                onClick={remove.run}
                className="hover:bg-destructive/10 hover:text-destructive"
            >
                <Trash2 />
            </ActionButton>
        </>
    );
}
