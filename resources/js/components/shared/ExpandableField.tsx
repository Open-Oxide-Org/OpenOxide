import { Maximize2, Minimize2 } from 'lucide-react';
import { type ReactNode, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';

/** Wraps an editor with an expand button; expanded, it renders in a portal above the sheet. */
export function ExpandableField({ label, render }: { label: string; render: (expanded: boolean) => ReactNode }) {
    const [expanded, setExpanded] = useState(false);

    useEffect(() => {
        if (!expanded) return;
        const onKey = (event: KeyboardEvent) => {
            if (event.key !== 'Escape') return;
            event.stopPropagation();
            event.preventDefault();
            setExpanded(false);
        };
        window.addEventListener('keydown', onKey, true);
        return () => window.removeEventListener('keydown', onKey, true);
    }, [expanded]);

    const toggle = (
        <button
            type="button"
            aria-label={expanded ? `Restore ${label}` : `Expand ${label}`}
            title={expanded ? 'Restore (Esc)' : 'Expand'}
            onClick={() => setExpanded(!expanded)}
            className="inline-flex size-6 cursor-pointer items-center justify-center rounded text-muted-foreground transition-colors outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
        >
            {expanded ? <Minimize2 className="size-3.5" /> : <Maximize2 className="size-3.5" />}
        </button>
    );

    if (expanded)
        return createPortal(
            <div
                role="dialog"
                aria-modal="true"
                aria-label={label}
                onPointerDown={(event) => event.stopPropagation()}
                className="pointer-events-auto fixed inset-2 z-[100] flex flex-col overflow-hidden rounded-xl border border-border bg-background shadow-2xl sm:inset-6"
            >
                <div className="flex items-center gap-2 border-b border-border/60 bg-muted/40 py-1.5 pr-2 pl-3">
                    <span className="text-xs font-medium text-foreground">{label}</span>
                    <div className="ml-auto">{toggle}</div>
                </div>
                <div className="min-h-0 flex-1 overflow-auto">{render(true)}</div>
            </div>,
            document.body,
        );

    return (
        <div className="relative">
            {render(false)}
            <div className="absolute top-1 right-1 z-10">{toggle}</div>
        </div>
    );
}
