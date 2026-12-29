/** Real DOM for what a canvas cannot offer: the selected table's details, and a list of tables. */
import { ArrowRight, KeyRound, Link2, ListTree, Table2, X } from 'lucide-react';
import { useState } from 'react';
import type { DiagramTable, SchemaGraph } from '../../../../lib/studioDiagram';
import { cn } from '../../../../lib/utils';
import { shortType, tableSummary } from '../diagramLayout';

const iconButton =
    'flex size-6 shrink-0 cursor-pointer items-center justify-center rounded text-muted-foreground outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50';

export function TableInspector({
    graph,
    table,
    onGo,
    onOpen,
    onClose,
}: {
    graph: SchemaGraph;
    table: DiagramTable;
    onGo: (table: string) => void;
    onOpen: (table: DiagramTable, view: 'data' | 'structure') => void;
    onClose: () => void;
}) {
    const targets = new Map(
        graph.relations.filter((entry) => entry.child === table.id).map((entry) => [entry.columns[0], entry.parent]),
    );
    const nameOf = (id: string) => graph.tables.find((entry) => entry.id === id)?.name ?? '';
    return (
        <div
            role="dialog"
            aria-label={`Table ${table.name}`}
            className="absolute top-2 right-2 z-10 flex max-h-[calc(100%-4rem)] w-72 max-w-[calc(100%-1rem)] flex-col rounded-lg border border-border bg-popover text-xs text-popover-foreground shadow-lg"
        >
            <div className="flex items-center gap-1 border-b border-border/60 py-1 pr-1 pl-2.5">
                <span className="min-w-0 flex-1 truncate font-semibold" title={table.name}>
                    {table.name}
                </span>
                <span className="shrink-0 text-[11px] text-muted-foreground">{tableSummary(table)}</span>
                {!table.external && (
                    <>
                        <button
                            type="button"
                            className={iconButton}
                            aria-label={`Open ${table.name} data`}
                            title="Open data"
                            onClick={() => onOpen(table, 'data')}
                        >
                            <Table2 className="size-3.5" />
                        </button>
                        <button
                            type="button"
                            className={iconButton}
                            aria-label={`Open ${table.name} structure`}
                            title="Open structure"
                            onClick={() => onOpen(table, 'structure')}
                        >
                            <ListTree className="size-3.5" />
                        </button>
                    </>
                )}
                <button type="button" className={iconButton} aria-label="Close table" title="Close" onClick={onClose}>
                    <X className="size-3.5" />
                </button>
            </div>
            <ul className="min-h-0 overflow-y-auto py-1 font-mono text-[11.5px]">
                {table.columns.map((column) => {
                    const target = targets.get(column.name);
                    const Icon = column.primary ? KeyRound : column.foreign ? Link2 : null;
                    return (
                        <li key={column.name} className="flex h-6 items-center gap-1.5 px-2.5">
                            <span className="flex w-3 shrink-0 justify-center">
                                {Icon && (
                                    <Icon
                                        aria-label={column.primary ? 'Primary key' : 'Foreign key'}
                                        className={cn('size-3', column.primary ? 'text-(--erd-pk)' : 'text-info')}
                                    />
                                )}
                            </span>
                            <span className="min-w-0 flex-1 truncate" title={column.name}>
                                {column.name}
                            </span>
                            <span className="max-w-24 shrink-0 truncate text-muted-foreground" title={column.type}>
                                {shortType(column.type)}
                                {column.nullable && '?'}
                            </span>
                            {target !== undefined && (
                                <button
                                    type="button"
                                    className={cn(iconButton, 'size-5')}
                                    aria-label={`Go to ${nameOf(target)}`}
                                    title={`Go to ${nameOf(target)}`}
                                    onClick={() => onGo(target)}
                                >
                                    <ArrowRight className="size-3" />
                                </button>
                            )}
                        </li>
                    );
                })}
            </ul>
        </div>
    );
}

export function TableList({ tables, onGo }: { tables: DiagramTable[]; onGo: (table: string) => void }) {
    const [filter, setFilter] = useState('');
    const term = filter.trim().toLowerCase();
    const found = term ? tables.filter((table) => table.name.toLowerCase().includes(term)) : tables;
    return (
        <div className="absolute top-11 left-2 z-10 flex max-h-[calc(100%-6rem)] w-60 flex-col rounded-lg border border-border bg-popover text-xs text-popover-foreground shadow-lg">
            <input
                autoFocus
                aria-label="Filter table list"
                placeholder="Filter tables…"
                value={filter}
                onChange={(event) => setFilter(event.target.value)}
                className="h-7 shrink-0 border-b border-border/60 bg-transparent px-2.5 outline-none placeholder:text-muted-foreground"
            />
            <ul aria-label="Tables" className="min-h-0 overflow-y-auto py-1">
                {found.map((table) => (
                    <li key={table.id} className="[contain-intrinsic-size:auto_24px] [content-visibility:auto]">
                        <button
                            type="button"
                            onClick={() => onGo(table.id)}
                            className="h-6 w-full cursor-pointer truncate px-2.5 text-left font-mono outline-none hover:text-foreground focus-visible:bg-accent"
                        >
                            {table.name}
                        </button>
                    </li>
                ))}
            </ul>
        </div>
    );
}
