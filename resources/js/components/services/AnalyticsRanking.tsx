import type { ReactNode } from 'react';
import { cn } from '../../lib/utils';
import { formatBytes } from '../shared/serviceStats';
import { type Ranked, share } from './analyticsFormat';

export interface RankingRow extends Ranked {
    label: ReactNode;
    title: string;
    /** The bar's color, when it stands for something. */
    tone?: string;
}

/** Rows busiest first, each over a bar of its share of all requests. */
export function AnalyticsRanking({
    heading,
    rows,
    total,
    active,
    onActive,
}: {
    heading: string;
    rows: RankingRow[];
    total: number;
    active?: string | null;
    onActive?: (value: string | null) => void;
}) {
    return (
        <table className="w-full table-fixed text-xs">
            <thead className="text-[11px] text-muted-foreground">
                <tr>
                    <th className="pb-1 text-left font-medium">{heading}</th>
                    <th className="hidden w-20 pb-1 text-right font-medium @sm:table-cell">Sent</th>
                    <th className="w-20 pb-1 text-right font-medium">Requests</th>
                    <th className="w-14 pb-1 text-right font-medium">Share</th>
                </tr>
            </thead>
            <tbody className="tabular-nums" onMouseLeave={() => onActive?.(null)}>
                {rows.map((row) => (
                    <tr
                        key={row.value}
                        onMouseEnter={() => onActive?.(row.value)}
                        className={cn(
                            // The bar spans the row, under all of its cells.
                            'relative h-9 transition-colors hover:bg-muted',
                            active === row.value && 'bg-muted',
                        )}
                    >
                        <td className="pb-1">
                            <span className="flex min-w-0 items-center gap-2 text-foreground" title={row.title}>
                                {row.label}
                            </span>
                            <span
                                aria-hidden
                                className="absolute inset-x-0 bottom-0.5 h-1 overflow-hidden rounded-full bg-muted"
                            >
                                <span
                                    className={cn(
                                        'block h-full min-w-0.5 rounded-full transition-[width] duration-700 ease-[cubic-bezier(0.32,0.72,0,1)] motion-reduce:transition-none',
                                        row.tone ?? 'bg-metric-cpu',
                                    )}
                                    style={{ width: `${total ? (row.requests / total) * 100 : 0}%` }}
                                />
                            </span>
                        </td>
                        <td className="hidden pb-1 text-right text-muted-foreground @sm:table-cell">
                            {formatBytes(row.bytes_sent)}
                        </td>
                        <td className="pb-1 text-right font-medium text-foreground">{row.requests.toLocaleString()}</td>
                        <td className="pb-1 text-right text-muted-foreground">{share(row.requests, total)}</td>
                    </tr>
                ))}
            </tbody>
        </table>
    );
}
