import type { ReactNode } from 'react';
import { cn } from '../../../lib/utils';

/** Two tables beside each other on wide screens, one above the other otherwise. */
export function TablePanes({ children }: { children: ReactNode }) {
    return (
        <div className="grid shrink-0 grid-cols-1 gap-4 xl:min-h-112 xl:flex-1 xl:shrink xl:grid-cols-2 xl:grid-rows-[minmax(0,1fr)]">
            {children}
        </div>
    );
}

const DOT = {
    ok: 'bg-success-solid',
    attention: 'bg-warning-solid',
    idle: 'bg-muted-foreground/40',
} as const;

/** A few words on the state of what the table lists, beside its title. */
export interface PaneStatus {
    tone: keyof typeof DOT;
    label: string;
    hint?: string;
}

/** A titled card around one table and the controls that act on it. Its columns follow the card's width. */
export function TablePane({
    title,
    count,
    countHint,
    status,
    actions,
    toolbar,
    children,
}: {
    title: string;
    count?: number;
    countHint?: string;
    status?: PaneStatus;
    actions?: ReactNode;
    toolbar?: ReactNode;
    children: ReactNode;
}) {
    return (
        <section
            aria-label={title}
            className="@container flex h-112 min-w-0 flex-col overflow-hidden rounded-xl border border-border/70 bg-card/40 xl:h-auto"
        >
            <header className="flex min-h-13 shrink-0 items-center gap-2 px-3">
                <h3 className="flex min-w-0 flex-1 items-baseline gap-1.5 text-[13px] font-medium text-foreground">
                    <span className="truncate">{title}</span>
                    {count !== undefined && (
                        <span title={countHint} className="font-normal text-muted-foreground tabular-nums">
                            {count.toLocaleString()}
                        </span>
                    )}
                    {status && (
                        <span
                            title={status.hint}
                            aria-live="polite"
                            className="ml-1.5 flex min-w-0 items-baseline gap-1.5 text-xs font-normal text-muted-foreground"
                        >
                            <span
                                aria-hidden
                                className={cn('size-1.5 shrink-0 self-center rounded-full', DOT[status.tone])}
                            />
                            <span className="truncate">{status.label}</span>
                        </span>
                    )}
                </h3>
                {actions}
            </header>
            {toolbar && (
                <div className="flex shrink-0 flex-wrap items-center gap-2 px-3 pb-3 [&>label]:min-w-32 [&>label]:basis-32">
                    {toolbar}
                </div>
            )}
            {/* The card is the frame, so the table or empty state inside drops its own. */}
            <div className="flex min-h-0 flex-1 flex-col border-t border-border/70 [&>[data-slot]]:flex-1 [&>[data-slot]]:rounded-none [&>[data-slot]]:border-0 [&>[data-slot]]:bg-transparent">
                {children}
            </div>
        </section>
    );
}
