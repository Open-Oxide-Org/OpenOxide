import type { ReactNode } from 'react';
import { DotLabel } from '../../../ui/dot-label';
import { formatSize } from '../MetricCharts';
import type { ProcessTable } from './processes';

/** The server's own load, in one quiet line beside the page title. */
export function ProcessVitals({ table, live, stale }: { table: ProcessTable; live: boolean; stale: boolean }) {
    return (
        <dl className="mr-2 flex items-center gap-4 text-xs whitespace-nowrap text-muted-foreground tabular-nums max-lg:hidden">
            <Vital label="CPU" title={`Across ${table.cores} ${table.cores === 1 ? 'core' : 'cores'}`}>
                {table.cpu_pending ? '—' : `${table.cpu_percent.toFixed(0)}%`}
            </Vital>
            <Vital label="RAM">
                {formatSize(table.mem_used)}
                <span className="font-normal text-muted-foreground"> / {formatSize(table.mem_total)}</span>
            </Vital>
            <Vital label="Load" title="Average over 1, 5 and 15 minutes">
                {[table.load1, table.load5, table.load15].map((load) => load.toFixed(2)).join('  ')}
            </Vital>
            <div className="border-l border-border pl-4">
                <dt className="sr-only">Refresh</dt>
                <dd>
                    {stale ? (
                        <DotLabel tone="warning">Stale</DotLabel>
                    ) : (
                        <DotLabel tone={live ? 'success' : 'muted'}>{live ? 'Live' : 'Paused'}</DotLabel>
                    )}
                </dd>
            </div>
        </dl>
    );
}

function Vital({ label, title, children }: { label: string; title?: string; children: ReactNode }) {
    return (
        <div title={title} className="flex items-baseline gap-1.5">
            <dt>{label}</dt>
            <dd className="font-medium whitespace-pre text-foreground">{children}</dd>
        </div>
    );
}
