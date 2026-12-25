/** What can be done with the checked rows, in the same quiet strip as the pending changes. */
import { Copy, Download, FileSpreadsheet, FileText, Trash2, X } from 'lucide-react';
import { Button } from '../../ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../../ui/dropdown';

const quiet = 'text-muted-foreground [&_svg]:size-3.5';
const labelled = 'h-7 gap-1 px-2 text-muted-foreground';

export function SelectionBar({
    count,
    onClear,
    onCopyJson,
    onCopyInsert,
    onExport,
    onDelete,
}: {
    count: number;
    onClear: () => void;
    onCopyJson: () => void;
    /** SQL engines only. */
    onCopyInsert?: () => void;
    onExport: (format: 'csv' | 'json') => void;
    /** Set while rows can be deleted; the delete is staged, not run. */
    onDelete?: () => void;
}) {
    return (
        <div role="region" aria-label="Selected rows" className="shrink-0 border-t border-border/60 bg-card">
            <div className="flex min-h-10 flex-wrap items-center gap-1 bg-muted/30 py-1 pr-2 pl-3">
                <span role="status" className="text-xs font-medium text-foreground tabular-nums">
                    {count} selected
                </span>
                <Button
                    variant="ghost"
                    size="icon-sm"
                    className={`${quiet} mr-auto`}
                    aria-label="Clear selection"
                    title="Clear selection"
                    onClick={onClear}
                >
                    <X />
                </Button>
                <Button
                    variant="ghost"
                    size="sm"
                    className={labelled}
                    aria-label="Copy JSON"
                    title="Copy as JSON"
                    onClick={onCopyJson}
                >
                    <Copy />
                    JSON
                </Button>
                {onCopyInsert && (
                    <Button
                        variant="ghost"
                        size="sm"
                        className={labelled}
                        aria-label="Copy INSERT"
                        title="Copy as INSERT statements"
                        onClick={onCopyInsert}
                    >
                        <Copy />
                        INSERT
                    </Button>
                )}
                <DropdownMenu>
                    <DropdownMenuTrigger
                        render={
                            <Button
                                variant="ghost"
                                size="icon-sm"
                                className={quiet}
                                aria-label="Export selected rows"
                                title="Export selected rows"
                            >
                                <Download />
                            </Button>
                        }
                    />
                    <DropdownMenuContent align="end" className="min-w-40">
                        <DropdownMenuItem onClick={() => onExport('csv')}>
                            <FileSpreadsheet />
                            Export as CSV
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => onExport('json')}>
                            <FileText />
                            Export as JSON
                        </DropdownMenuItem>
                    </DropdownMenuContent>
                </DropdownMenu>
                {onDelete && (
                    <Button
                        variant="ghost"
                        size="icon-sm"
                        className={`${quiet} hover:bg-destructive/10 hover:text-destructive`}
                        aria-label="Delete selected rows"
                        title="Delete selected rows (staged until you save)"
                        onClick={onDelete}
                    >
                        <Trash2 />
                    </Button>
                )}
            </div>
        </div>
    );
}
