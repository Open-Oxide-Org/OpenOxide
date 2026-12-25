import { EditorView } from '@codemirror/view';
import CodeMirror from '@uiw/react-codemirror';
import { Copy, Loader2, SquarePen, Table2 } from 'lucide-react';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { codeExtensions } from '../../lib/codemirror';
import type { StudioEngine, StudioItem } from '../../lib/studioCompletion';
import {
    type ColumnKey,
    type IndexInfo,
    loadStructure,
    type Section,
    type SqlStructure,
    type StudioRead,
    type Structure,
} from '../../lib/studioStructure';
import { toast } from '../../lib/toast';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';

/** Structures kept per database and table until the explorer reloads or a statement writes. */
export function useStructureCache(items: StudioItem[], writes: number) {
    const [cache, setCache] = useState(() => new Map<string, Promise<Structure>>());
    const [seen, setSeen] = useState({ items, writes });
    if (seen.items !== items || seen.writes !== writes) {
        setSeen({ items, writes });
        setCache(new Map());
    }
    return cache;
}

/** `item` is `null` while there is nothing to look up. */
export function useStructure(
    cache: Map<string, Promise<Structure>>,
    engine: StudioEngine,
    database: string | null,
    item: StudioItem | null,
    read: StudioRead,
) {
    const key = item && JSON.stringify([database, item.schema, item.name]);
    const [loaded, setLoaded] = useState<{ key: string; structure?: Structure; error?: string } | null>(null);

    useEffect(() => {
        if (!item || !key) return;
        let current = true;
        let pending = cache.get(key);
        if (!pending) {
            pending = loadStructure(engine, item, read);
            cache.set(key, pending);
        }
        pending.then(
            (structure) => current && setLoaded({ key, structure }),
            (failure: unknown) => {
                cache.delete(key);
                if (current) setLoaded({ key, error: failure instanceof Error ? failure.message : 'Lookup failed.' });
            },
        );
        return () => {
            current = false;
        };
        // `key` stands for the item and database; `read` follows them.
    }, [cache, key, engine]);

    // A revalidation keeps the same table on screen until the new answer is in.
    return loaded?.key === key ? loaded : null;
}

export const KEY_TONES: Record<ColumnKey, string> = {
    PK: 'bg-amber-500/15 text-amber-700 dark:text-amber-300',
    UNI: 'bg-sky-500/15 text-sky-700 dark:text-sky-300',
    MUL: 'bg-muted text-muted-foreground',
};

export function Badge({ children, className }: { children: ReactNode; className?: string }) {
    return (
        <span
            className={cn(
                'rounded bg-muted px-1.5 py-px text-[10px] font-medium whitespace-nowrap text-muted-foreground',
                className,
            )}
        >
            {children}
        </span>
    );
}

export const Empty = () => <span className="text-muted-foreground/50">—</span>;

export function Block({
    title,
    count,
    actions,
    children,
}: {
    title: string;
    count?: number;
    actions?: ReactNode;
    children: ReactNode;
}) {
    return (
        <section aria-label={title} className="min-w-0">
            <div className="mb-1.5 flex min-h-6 items-center gap-2">
                <h3 className="text-xs font-semibold">{title}</h3>
                {count !== undefined && <span className="text-[11px] text-muted-foreground tabular-nums">{count}</span>}
                <div className="ml-auto flex items-center gap-1">{actions}</div>
            </div>
            {children}
        </section>
    );
}

const note = 'rounded-lg border border-dashed border-border/70 px-3 py-3 text-xs text-muted-foreground';

export function Grid<T>({
    title,
    section,
    empty,
    head,
    row,
}: {
    title: string;
    section: Section<T[]>;
    empty: string;
    head: string[];
    row: (entry: T) => ReactNode[];
}) {
    return (
        <Block title={title} count={section.data?.length}>
            {section.error !== undefined ? (
                <p
                    role="alert"
                    className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 font-mono text-xs break-words text-destructive"
                >
                    {section.error}
                </p>
            ) : section.data.length === 0 ? (
                <p className={note}>{empty}</p>
            ) : (
                <div className="overflow-x-auto rounded-lg border border-border/70">
                    <table className="w-full border-collapse text-left text-xs tabular-nums">
                        <thead className="bg-muted/40 text-[11px] text-muted-foreground">
                            <tr>
                                {head.map((label) => (
                                    <th key={label} className="px-3 py-1.5 font-medium whitespace-nowrap">
                                        {label}
                                    </th>
                                ))}
                            </tr>
                        </thead>
                        <tbody>
                            {section.data.map((entry, index) => (
                                <tr key={index} className="border-t border-border/50 hover:bg-muted/30">
                                    {row(entry).map((cell, column) => (
                                        <td key={column} className="px-3 py-1.5 align-top font-mono">
                                            {cell}
                                        </td>
                                    ))}
                                </tr>
                            ))}
                        </tbody>
                    </table>
                </div>
            )}
        </Block>
    );
}

function Indexes({ section }: { section: Section<IndexInfo[]> }) {
    return (
        <Grid
            title="Indexes"
            section={section}
            empty="This table has no indexes."
            head={['Index name', 'Unique', 'Columns', 'Method']}
            row={(index) => [
                <span className="whitespace-nowrap">{index.name}</span>,
                index.unique ? <Badge className={KEY_TONES[index.primary ? 'PK' : 'UNI']}>UNIQUE</Badge> : <Empty />,
                index.columns.join(', '),
                <span className="text-muted-foreground">{index.method}</span>,
            ]}
        />
    );
}

export function Ddl({ engine, value }: { engine: StudioEngine; value: string }) {
    const extensions = useMemo(
        () => [
            ...codeExtensions('sql', [], undefined, engine),
            EditorView.lineWrapping,
            EditorView.contentAttributes.of({ 'aria-label': 'Table definition' }),
        ],
        [engine],
    );
    return (
        <CodeMirror
            value={value}
            readOnly
            extensions={extensions}
            theme="none"
            basicSetup={{ foldGutter: false, highlightActiveLine: false, highlightActiveLineGutter: false }}
            className="overflow-hidden rounded-lg border border-border/70 bg-card py-1.5"
        />
    );
}

function SqlSections({
    structure,
    engine,
    item,
    onJump,
    onLoad,
}: {
    structure: SqlStructure;
    engine: StudioEngine;
    item: StudioItem;
    onJump: (item: StudioItem) => void;
    onLoad: (query: string) => void;
}) {
    const { ddl } = structure;
    return (
        <>
            <Grid
                title="Columns"
                section={structure.columns}
                empty="No columns found. The table may have been dropped."
                head={['Name', 'Type', 'Nullable', 'Default', 'Extra / comment']}
                row={(column) => [
                    <span className="flex items-center gap-1.5 whitespace-nowrap">
                        {column.name}
                        {column.key && <Badge className={KEY_TONES[column.key]}>{column.key}</Badge>}
                    </span>,
                    <span className="block max-w-72 break-words text-sky-700 dark:text-sky-300">{column.type}</span>,
                    <span className={column.nullable ? undefined : 'text-muted-foreground'}>
                        {column.nullable ? 'YES' : 'NO'}
                    </span>,
                    column.default === null ? (
                        <Empty />
                    ) : (
                        <span className="block max-w-64 break-words">{column.default}</span>
                    ),
                    column.extra.length ? (
                        <span className="block max-w-80 break-words text-muted-foreground">
                            {column.extra.join(' · ')}
                        </span>
                    ) : (
                        <Empty />
                    ),
                ]}
            />
            <Indexes section={structure.indexes} />
            <Grid
                title="Foreign Keys"
                section={structure.foreignKeys}
                empty="This table has no foreign keys."
                head={['Constraint', 'Column', 'References', 'On update', 'On delete']}
                row={(key) => {
                    const { schema, name } = key.target;
                    const qualified = schema && schema !== item.schema ? `${schema}.${name}` : name;
                    return [
                        key.constraint,
                        key.columns.join(', '),
                        <button
                            type="button"
                            title={`Inspect ${qualified}`}
                            onClick={() => onJump({ name, schema: schema ?? item.schema })}
                            className="cursor-pointer rounded-sm text-left text-sky-700 underline decoration-dotted underline-offset-2 outline-none hover:decoration-solid focus-visible:ring-2 focus-visible:ring-ring/50 dark:text-sky-300"
                        >
                            {qualified}
                            {key.targetColumns.length > 0 && `.${key.targetColumns.join(', ')}`}
                        </button>,
                        key.onUpdate,
                        key.onDelete,
                    ];
                }}
            />
            <Block
                title="DDL"
                actions={
                    ddl.data && (
                        <>
                            <Button variant="ghost" size="xs" onClick={() => onLoad(ddl.data)}>
                                <SquarePen />
                                Load in editor
                            </Button>
                            <Button
                                variant="outline"
                                size="xs"
                                onClick={async () => {
                                    if (await copyText(ddl.data)) toast.success('DDL copied');
                                }}
                            >
                                <Copy />
                                Copy DDL
                            </Button>
                        </>
                    )
                }
            >
                {ddl.error !== undefined ? (
                    <p role="alert" className="font-mono text-xs break-words text-destructive">
                        {ddl.error}
                    </p>
                ) : ddl.data ? (
                    <Ddl engine={engine} value={ddl.data} />
                ) : (
                    <p className={note}>No definition is available for this table.</p>
                )}
            </Block>
        </>
    );
}

export function StudioStructurePanel({
    cache,
    engine,
    database,
    item,
    read,
    tabs,
    onJump,
    onLoad,
}: {
    cache: Map<string, Promise<Structure>>;
    engine: StudioEngine;
    database: string | null;
    item: StudioItem;
    read: StudioRead;
    /** The Data | Structure toggle, which shares this view's header. */
    tabs: ReactNode;
    onJump: (item: StudioItem) => void;
    onLoad: (query: string) => void;
}) {
    const loaded = useStructure(cache, engine, database, item, read);
    const structure = loaded?.structure;

    return (
        <div className="flex min-h-0 flex-1 flex-col">
            <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-2 gap-y-1 border-b border-border/60 px-2 py-1 text-xs">
                {tabs}
                <span className="flex min-w-0 items-center gap-1.5 font-mono font-medium">
                    <Table2 className="size-3.5 shrink-0 text-muted-foreground" />
                    <span className="truncate">{item.name}</span>
                </span>
                {structure?.badges.map((badge) => (
                    <Badge key={badge} className="tabular-nums">
                        {badge}
                    </Badge>
                ))}
            </div>
            {!loaded ? (
                <div role="status" className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
                    <Loader2 className="size-4 animate-spin" />
                    Loading structure…
                </div>
            ) : loaded.error !== undefined || !structure ? (
                <p
                    role="alert"
                    className="m-3 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 font-mono text-xs break-words text-destructive"
                >
                    {loaded.error}
                </p>
            ) : (
                // Keyed so a jump to another table starts at the top.
                <div key={loaded.key} className="min-h-0 flex-1 space-y-4 overflow-y-auto p-3">
                    {structure.kind === 'sql' && (
                        <SqlSections
                            structure={structure}
                            engine={engine}
                            item={item}
                            onJump={onJump}
                            onLoad={onLoad}
                        />
                    )}
                    {structure.kind === 'mongodb' && (
                        <>
                            <Grid
                                title="Fields"
                                section={structure.fields}
                                empty="No documents to infer fields from."
                                head={['Field', 'Types', 'Present in sample']}
                                row={(field) => [
                                    field.name,
                                    <span className="text-sky-700 dark:text-sky-300">{field.types.join(' | ')}</span>,
                                    `${field.present} / ${field.sampled}`,
                                ]}
                            />
                            <Indexes section={structure.indexes} />
                        </>
                    )}
                    {structure.kind === 'redis' && (
                        <dl className="grid max-w-md grid-cols-[auto_1fr] gap-x-6 gap-y-2 rounded-lg border border-border/70 p-3 text-xs">
                            {structure.facts.map((fact) => (
                                <div key={fact.label} className="contents">
                                    <dt className="text-muted-foreground">{fact.label}</dt>
                                    <dd className="font-mono tabular-nums">{fact.value}</dd>
                                </div>
                            ))}
                        </dl>
                    )}
                </div>
            )}
        </div>
    );
}
