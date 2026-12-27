/** The exact statements saving would run. */
import { Copy } from 'lucide-react';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { Button } from '../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';

export function SqlPreview({
    open,
    onClose,
    count,
    sql,
}: {
    open: boolean;
    onClose: () => void;
    count: number;
    /** The whole script, transaction included. */
    sql: string;
}) {
    return (
        <Sheet open={open} onOpenChange={(next) => !next && onClose()}>
            <SheetContent side="right" className="w-full sm:max-w-xl">
                <SheetHeader>
                    <SheetTitle>Preview SQL</SheetTitle>
                    <SheetDescription>
                        {count} unsaved change{count === 1 ? '' : 's'}, saved together or not at all.
                    </SheetDescription>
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
    );
}
