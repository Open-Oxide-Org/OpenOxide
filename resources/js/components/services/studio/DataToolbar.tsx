/**
 * The one row above the Data grid: the filter on the left, row actions on the right. It never wraps.
 * The grid portals its own actions into `slotRef`, so ticking a row never re-renders the studio.
 */
import { Check, Eye, Loader2, RotateCcw } from 'lucide-react';
import type { ReactNode, Ref } from 'react';
import { ActionButton, RowActions } from './RowActions';

export function DataToolbar({
    children,
    slotRef,
    grid,
    editing,
}: {
    /** The filter. */
    children: ReactNode;
    slotRef: Ref<HTMLDivElement>;
    /** Whether a grid is there to fill the slot. */
    grid: boolean;
    editing: {
        count: number;
        saving: boolean;
        /** Why saving is not possible right now. */
        blocked: string | null;
        onPreview: () => void;
        onDiscard: () => void;
        onSave: () => void;
    };
}) {
    const { count, saving, blocked, onPreview, onDiscard, onSave } = editing;
    const dirty = count > 0;
    const idle = { why: 'No rows to work on', run: () => {} };
    return (
        <div className="@container/data shrink-0 border-b border-border/60 bg-muted/30">
            <div role="toolbar" aria-label="Rows" className="flex h-9 flex-nowrap items-center gap-2 px-2">
                <div className="flex min-w-0 flex-1 items-center gap-1 overflow-hidden">{children}</div>
                <div className="flex shrink-0 items-center gap-0.5">
                    {grid ? (
                        <div ref={slotRef} className="flex items-center gap-0.5" />
                    ) : (
                        <RowActions insert={idle} remove={{ ...idle, count: 0 }} />
                    )}
                    <ActionButton label="Preview SQL" disabled={!dirty} onClick={onPreview}>
                        <Eye />
                    </ActionButton>
                    <ActionButton
                        label={dirty ? `Discard ${count} change${count === 1 ? '' : 's'}` : 'Discard changes'}
                        disabled={!dirty || saving}
                        onClick={onDiscard}
                    >
                        <RotateCcw />
                    </ActionButton>
                    <ActionButton
                        variant={dirty ? 'default' : 'ghost'}
                        className={dirty ? 'text-primary-foreground' : undefined}
                        label={
                            blocked ??
                            (dirty ? `Save ${count} change${count === 1 ? '' : 's'} (Ctrl/⌘ + S)` : 'Save changes')
                        }
                        aria-busy={saving}
                        disabled={!dirty || saving || blocked !== null}
                        onClick={onSave}
                    >
                        {saving ? <Loader2 className="animate-spin" /> : <Check />}
                    </ActionButton>
                </div>
            </div>
        </div>
    );
}
