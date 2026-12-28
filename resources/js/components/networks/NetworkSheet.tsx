import { type ReactNode, useEffect, useState } from 'react';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../ui/sheet';

/** What a sheet needs from the page that mounts it; `onClosed` runs once it has slid out. */
export interface SheetProps {
    open: boolean;
    onClose: () => void;
    onClosed?: () => void;
}

/** The side panel every network sheet opens in. */
export function NetworkSheet({
    open,
    onClose,
    onClosed,
    title,
    description,
    children,
}: SheetProps & {
    title: string;
    description: ReactNode;
    children: ReactNode;
}) {
    // Pages mount a sheet to open it, and one that starts open would not slide in.
    const [mounted, setMounted] = useState(false);
    useEffect(() => setMounted(true), []);

    return (
        <Sheet
            open={open && mounted}
            onOpenChange={(next) => !next && onClose()}
            onOpenChangeComplete={(next) => !next && onClosed?.()}
        >
            <SheetContent
                side="right"
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-lg"
            >
                <SheetHeader>
                    <SheetTitle className="truncate pr-8 leading-6">{title}</SheetTitle>
                    <SheetDescription>{description}</SheetDescription>
                </SheetHeader>
                {children}
            </SheetContent>
        </Sheet>
    );
}

export const SHEET_FORM = 'flex min-h-0 flex-1 flex-col';
export const SHEET_BODY = 'flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto p-6';
