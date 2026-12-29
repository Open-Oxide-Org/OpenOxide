import { X } from 'lucide-react';
import { Fragment } from 'react';
import type { DiagramRelation, SchemaGraph } from '../../../lib/studioDiagram';

/** The picked relation: its two ends, and what the constraint does. */
export function RelationDetails({
    graph,
    relation,
    onGo,
    onClose,
}: {
    graph: SchemaGraph;
    relation: DiagramRelation;
    onGo: (table: string) => void;
    onClose: () => void;
}) {
    const nameOf = (id: string) => graph.tables.find((table) => table.id === id)?.name ?? '';
    const ends = [
        [relation.child, relation.columns],
        [relation.parent, relation.parentColumns],
    ] as const;
    return (
        <div
            role="dialog"
            aria-label="Relation"
            className="flex flex-col gap-1.5 rounded-lg border border-border bg-popover px-3 py-2 text-xs text-popover-foreground shadow-lg"
        >
            <div className="flex items-start gap-3">
                <p className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 font-mono">
                    {ends.map(([table, columns], index) => (
                        <Fragment key={index}>
                            {index > 0 && <span className="text-info">→</span>}
                            <button
                                type="button"
                                title={`Go to ${nameOf(table)}`}
                                onClick={() => onGo(table)}
                                className="cursor-pointer rounded break-all outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                                <span className="font-semibold">{nameOf(table)}</span>.{columns.join(', ')}
                            </button>
                        </Fragment>
                    ))}
                </p>
                <button
                    type="button"
                    aria-label="Close relation"
                    title="Close"
                    onClick={onClose}
                    className="cursor-pointer text-muted-foreground hover:text-foreground"
                >
                    <X className="size-3.5" />
                </button>
            </div>
            <p className="text-muted-foreground">
                {relation.unique ? 'One to one' : 'Many to one'}, {relation.required ? 'required' : 'optional'} · On
                delete {relation.onDelete.toLowerCase()} · On update {relation.onUpdate.toLowerCase()}
            </p>
            <p className="font-mono text-[10.5px] break-all text-muted-foreground">{relation.constraint}</p>
        </div>
    );
}
