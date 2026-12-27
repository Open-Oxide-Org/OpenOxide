import type { ReactNode } from 'react';
import { FileText } from 'lucide-react';
import { DotLabel } from '../ui/dot-label';
import { SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';

// The panel width and inset shared with the deployment logs sidebar.
export const VARIABLES_SHEET_CLS =
    'gap-0 overflow-hidden p-0 data-[side=right]:w-[calc(100%-1.5rem)] sm:data-[side=right]:max-w-[600px]';
// The editor's border is the only separator, so the panel draws no rules of its own around it.
export const VARIABLES_BODY_CLS = 'flex min-h-0 flex-1 flex-col';
export const VARIABLES_FOOTER_CLS = 'border-t-0 bg-transparent px-6 py-4';

export function VariablesSheetHeader({
    state,
    fileName,
    children,
}: {
    state: 'unsaved' | 'saved' | null;
    fileName: string;
    /** Further facts for the line under the title, led by whose variables these are. */
    children: ReactNode;
}) {
    return (
        <SheetHeader className="gap-2.5 border-b-0 pr-14 pb-4">
            <div className="flex flex-wrap items-center gap-2.5">
                <SheetTitle>Environment variables</SheetTitle>
                <span role="status">
                    {state && (
                        <DotLabel tone={state === 'saved' ? 'success' : 'warning'} className="text-xs font-medium">
                            {state === 'saved' ? 'Saved' : 'Unsaved'}
                        </DotLabel>
                    )}
                </span>
            </div>
            <SheetDescription className="flex flex-wrap items-center gap-x-4 gap-y-1">
                {children}
                <span className="flex items-center gap-1.5 font-mono">
                    <FileText className="size-3.5" />
                    {fileName}
                </span>
            </SheetDescription>
        </SheetHeader>
    );
}
