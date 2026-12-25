import { RefreshCw } from 'lucide-react';
import type { ReactNode } from 'react';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';

/** The hairline frame shared with `DataTable` and `TableEmpty`. */
export const CARD = 'rounded-xl border border-border/70 bg-card/40';

const DOT = {
    ok: 'bg-emerald-500',
    attention: 'bg-amber-500',
    idle: 'bg-muted-foreground/40',
} as const;

export function SectionHeader({
    title,
    badge,
    tone,
    status,
    loading,
    onReload,
    children,
}: {
    title: string;
    badge?: ReactNode;
    tone: keyof typeof DOT;
    status: ReactNode;
    loading: boolean;
    onReload: () => void;
    /** Actions after Refresh. */
    children?: ReactNode;
}) {
    return (
        <div className={cn(CARD, 'flex shrink-0 flex-wrap items-center gap-x-4 gap-y-3 px-4 py-3')}>
            <div className="min-w-48 flex-1">
                <div className="flex min-w-0 items-center gap-2">
                    <h3 className="truncate text-sm font-medium text-foreground">{title}</h3>
                    {badge && (
                        <span className="shrink-0 rounded border border-border px-1.5 font-mono text-[11px] leading-4.5 text-muted-foreground">
                            {badge}
                        </span>
                    )}
                </div>
                <p aria-live="polite" className="mt-0.5 flex items-center gap-2 text-xs text-muted-foreground">
                    <span aria-hidden className={cn('size-1.5 shrink-0 rounded-full', DOT[tone])} />
                    <span className="min-w-0 truncate tabular-nums">{status}</span>
                </p>
            </div>
            <div className="ml-auto flex items-center gap-2">
                <Button type="button" variant="outline" size="sm" onClick={onReload} disabled={loading}>
                    <RefreshCw className={cn(loading && 'animate-spin')} />
                    Refresh
                </Button>
                {children}
            </div>
        </div>
    );
}
