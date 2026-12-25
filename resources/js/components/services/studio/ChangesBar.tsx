/** The pending-changes bar, with the exact statements saving would run. */
import { Copy, Eye, Loader2, RotateCcw } from 'lucide-react';
import { useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { Button } from '../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';

const quiet = 'text-muted-foreground [&_svg]:size-3.5';

export function ChangesBar({
    count,
    sql,
    saving,
    blocked,
    error,
    onDiscard,
    onSave,
}: {
    count: number;
    /** The whole script, transaction included. */
    sql: string;
    saving: boolean;
    /** Why saving is not possible right now. */
    blocked: string | null;
    error: string | null;
    onDiscard: () => void;
    onSave: () => void;
}) {
    const [preview, setPreview] = useState(false);
    const label = `${count} unsaved change${count === 1 ? '' : 's'}`;

    return (
        <div
            role="region"
            aria-label="Unsaved changes"
            className="sticky bottom-0 z-10 shrink-0 border-t border-border/60 bg-card"
        >
            {error && (
                <p
                    role="alert"
                    className="max-h-20 overflow-y-auto border-b border-border/60 bg-destructive/5 px-3 py-1.5 font-mono text-xs break-words text-destructive"
                >
                    {error}
                </p>
            )}
            {/* The tint of the toolbar and pagination bar, over an opaque base since the bar is sticky. */}
            <div className="flex min-h-10 flex-wrap items-center gap-1 bg-muted/30 py-1 pr-2 pl-3">
                <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-warning-solid" />
                <span role="status" className="mr-auto pl-1 text-xs font-medium text-foreground tabular-nums">
                    {label}
                </span>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    className={quiet}
                    aria-label="Preview SQL"
                    title="Preview SQL"
                    onClick={() => setPreview(true)}
                >
                    <Eye />
                </Button>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    className={quiet}
                    aria-label="Discard changes"
                    title="Discard changes"
                    disabled={saving}
                    onClick={onDiscard}
                >
                    <RotateCcw />
                </Button>
                <Button
                    size="sm"
                    className="ml-1 h-7 px-3"
                    title={blocked ?? 'Save changes'}
                    disabled={saving || blocked !== null}
                    onClick={onSave}
                >
                    {saving && <Loader2 className="animate-spin" />}
                    Save
                </Button>
            </div>
            <Sheet open={preview} onOpenChange={setPreview}>
                <SheetContent side="right" className="w-full sm:max-w-xl">
                    <SheetHeader>
                        <SheetTitle>Preview SQL</SheetTitle>
                        <SheetDescription>{label}, saved together or not at all.</SheetDescription>
                    </SheetHeader>
                    <pre
                        aria-label="SQL statements"
                        className="min-h-0 flex-1 overflow-auto p-6 font-mono text-xs leading-5 break-words whitespace-pre-wrap"
                    >
                        {sql}
                    </pre>
                    <SheetFooter>
                        <Button
                            variant="outline"
                            size="sm"
                            onClick={async () => {
                                if (await copyText(sql)) toast.success('Copied');
                            }}
                        >
                            <Copy />
                            Copy
                        </Button>
                    </SheetFooter>
                </SheetContent>
            </Sheet>
        </div>
    );
}
