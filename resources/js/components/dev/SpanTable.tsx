import type { ComponentProps, ReactNode } from 'react';
import { clock, durationTone, formatUs, type Span } from '../../lib/devInspector';
import { cn } from '../../lib/utils';
import { DotLabel } from '../ui/dot-label';
import { DataTable, TableEmpty, Td, Th, Tr } from '../ui/table';

export interface Column {
    title: string;
    width?: number;
    mono?: boolean;
    cell: (span: Span) => ReactNode;
}

/** What a column without a width of its own needs before the table scrolls sideways instead. */
const FLEXIBLE_WIDTH = 170;

/** A titled part of a tab. Side by side in a grid, its table or empty state fills the row's height. */
export function Section({
    title,
    count,
    note,
    action,
    children,
}: {
    title: string;
    count?: number;
    note?: ReactNode;
    action?: ReactNode;
    children: ReactNode;
}) {
    return (
        <section className="flex min-w-0 shrink-0 flex-col gap-2.5">
            <div className="flex min-h-8 items-center justify-between gap-3">
                <h3 className="flex min-w-0 items-baseline gap-2 text-sm font-semibold text-foreground">
                    <span className="truncate">{title}</span>
                    {count !== undefined && count > 0 && (
                        <span className="text-xs font-normal text-muted-foreground tabular-nums">{count}</span>
                    )}
                    {note && <span className="truncate text-xs font-normal text-muted-foreground">{note}</span>}
                </h3>
                {action}
            </div>
            {children}
        </section>
    );
}

/** A table as tall as its rows: the shared one stretches and shrinks to fill a flex column. */
export function Table(props: ComponentProps<typeof DataTable>) {
    return (
        <div className="flex flex-1 shrink-0 flex-col">
            <DataTable {...props} />
        </div>
    );
}

/** A plain header: the shared one guesses an icon from the word, which fits only some of these. */
export function Col(props: Omit<ComponentProps<typeof Th>, 'icon'>) {
    return <Th {...props} icon={<></>} />;
}

export function Empty({ className, ...props }: ComponentProps<typeof TableEmpty>) {
    return <TableEmpty {...props} className={cn('min-h-32 flex-1 py-8', className)} />;
}

/** Spans as rows; clicking one opens its trace. */
export function SpanTable({
    spans,
    label,
    columns,
    empty,
    hint,
    bars = false,
    onOpen,
}: {
    spans: Span[];
    /** The first column: what the span was. */
    label: {
        title: string;
        minWidth?: number;
        cell: (span: Span) => ReactNode;
        hover?: (span: Span) => string | undefined;
    };
    columns: Column[];
    empty: string;
    hint?: string;
    /** Draws each duration against the longest. */
    bars?: boolean;
    onOpen: (traceId: string) => void;
}) {
    if (spans.length === 0) return <Empty title={empty} hint={hint} />;
    const longest = Math.max(1, ...spans.map((span) => span.durationUs));
    const durationWidth = bars ? 150 : 90;
    const whenWidth = 100;
    const minWidth = columns.reduce(
        (sum, column) => sum + (column.width ?? FLEXIBLE_WIDTH),
        (label.minWidth ?? FLEXIBLE_WIDTH) + durationWidth + whenWidth,
    );
    return (
        <Table
            minWidth={minWidth}
            className="max-h-96"
            head={
                <>
                    <Col first>{label.title}</Col>
                    {columns.map((column) => (
                        <Col key={column.title} width={column.width}>
                            {column.title}
                        </Col>
                    ))}
                    <Col width={durationWidth}>Duration</Col>
                    <Col width={whenWidth}>When</Col>
                </>
            }
        >
            {spans.map((span) => (
                <Tr key={span.spanId} onClick={() => onOpen(span.traceId)}>
                    <Td first height={40}>
                        <DotLabel tone={span.error ? 'danger' : 'success'} title={label.hover?.(span)}>
                            {label.cell(span)}
                        </DotLabel>
                    </Td>
                    {columns.map((column) => (
                        <Td key={column.title} height={40} mono={column.mono} muted>
                            {column.cell(span)}
                        </Td>
                    ))}
                    <Td height={40}>
                        <span className={cn(bars && 'w-14 shrink-0', durationTone(span.durationUs))}>
                            {formatUs(span.durationUs)}
                        </span>
                        {bars && (
                            <span aria-hidden className="h-1 flex-1 overflow-hidden rounded-full bg-foreground/[0.06]">
                                <span
                                    className="block h-full min-w-0.5 rounded-full bg-foreground/40"
                                    style={{ width: `${(span.durationUs / longest) * 100}%` }}
                                />
                            </span>
                        )}
                    </Td>
                    <Td height={40} muted>
                        {clock(span.startUs)}
                    </Td>
                </Tr>
            ))}
        </Table>
    );
}
