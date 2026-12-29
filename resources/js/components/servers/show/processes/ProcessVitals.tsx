import { Fragment, type ReactNode } from 'react';
import { GaugeRing } from '../../../shared/GaugeRing';
import { DotLabel } from '../../../ui/dot-label';
import { Tooltip } from '../../../ui/tooltip';
import { formatSize } from '../MetricCharts';
import type { ProcessTable } from './processes';

/** CPU and memory as ring gauges beside the page title. The table polls on its own, so there is nothing to pause or refresh. */
export function ProcessVitals({ table, stale }: { table: ProcessTable; stale: boolean }) {
    const memPercent = table.mem_total > 0 ? (table.mem_used / table.mem_total) * 100 : 0;
    const cores = `${table.cores} ${table.cores === 1 ? 'core' : 'cores'}`;
    const memory = `${formatSize(table.mem_used)} of ${formatSize(table.mem_total)}`;

    return (
        <div className="mr-2 flex items-center gap-4 text-xs whitespace-nowrap tabular-nums max-lg:hidden">
            <Vital
                label="CPU"
                percent={table.cpu_percent}
                ready={!table.cpu_pending}
                detail={cores}
                rows={[
                    ['Used', table.cpu_pending ? '—' : `${table.cpu_percent.toFixed(1)}%`],
                    ['Across', cores],
                ]}
            />
            <Vital label="RAM" percent={memPercent} detail={formatSize(table.mem_used)} rows={[['Used', memory]]} />
            {stale && (
                <div className="border-l border-border pl-4">
                    <DotLabel tone="warning">Stale</DotLabel>
                </div>
            )}
        </div>
    );
}

function Vital({
    label,
    percent,
    ready = true,
    detail,
    rows,
}: {
    label: string;
    percent: number;
    ready?: boolean;
    detail: ReactNode;
    rows: [string, string][];
}) {
    const value = Math.round(percent);

    return (
        <Tooltip
            side="bottom"
            align="end"
            className="px-3 py-2.5"
            content={
                <div className="flex max-w-56 flex-col gap-1.5 font-normal tabular-nums">
                    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1">
                        {rows.map(([term, text]) => (
                            <Fragment key={term}>
                                <dt className="text-muted-foreground">{term}</dt>
                                <dd className="text-right">{text}</dd>
                            </Fragment>
                        ))}
                    </dl>
                </div>
            }
        >
            <div
                role="group"
                tabIndex={0}
                aria-label={`${label} ${ready ? `${value}%` : 'not read yet'}, ${rows.map((row) => row.join(' ')).join(', ')}`}
                className="flex items-center gap-2 rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
                <GaugeRing value={value} ready={ready} healthy="stroke-success" />
                <span className="flex flex-col">
                    <span className="text-xs/4 font-medium text-foreground/85">{label}</span>
                    <span className="text-[11px]/4 text-muted-foreground max-xl:hidden">{detail}</span>
                </span>
            </div>
        </Tooltip>
    );
}
