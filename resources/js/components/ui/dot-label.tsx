import type { ReactNode } from 'react';
import { cn } from '../../lib/utils';

export type DotTone = 'success' | 'danger' | 'warning' | 'info' | 'muted';

export const DOT_CLASS: Record<DotTone, string> = {
    success: 'bg-emerald-500',
    danger: 'bg-rose-500',
    warning: 'bg-amber-500',
    info: 'bg-sky-500',
    muted: 'bg-muted-foreground/50',
};

/** How every status reads in lists, tables and cards: a small coloured dot, then plain text. */
export function DotLabel({
    tone,
    pulse = false,
    title,
    children,
    className,
}: {
    tone: DotTone;
    /** For work in progress only. */
    pulse?: boolean;
    title?: string;
    children: ReactNode;
    className?: string;
}) {
    return (
        <span title={title} className={cn('inline-flex min-w-0 items-center gap-1.5', className)}>
            <span
                aria-hidden
                className={cn('size-1.5 shrink-0 rounded-full', DOT_CLASS[tone], pulse && 'animate-pulse')}
            />
            <span className="truncate">{children}</span>
        </span>
    );
}
