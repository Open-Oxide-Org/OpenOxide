/** The database explorer: tables, views, indexes, functions and triggers, each with its actions. */
import {
    ChevronRight,
    Columns3,
    Copy,
    Database,
    Eraser,
    Eye,
    FileCode2,
    ListTree,
    Loader2,
    LockOpen,
    MoreHorizontal,
    RefreshCw,
    SquareFunction,
    Table2,
    TableProperties,
    Trash2,
    TriangleAlert,
    Workflow,
    X,
    Zap,
} from 'lucide-react';
import {
    type ComponentType,
    memo,
    type MouseEvent,
    type ReactNode,
    useEffect,
    useLayoutEffect,
    useMemo,
    useRef,
    useState,
} from 'react';
import { copyText } from '../../../lib/clipboard';
import { sqlFamily, type StudioEngine, type StudioItem } from '../../../lib/studioCompletion';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { ConfirmDialog } from '../../ListKit';
import { Button } from '../../ui/button';
import {
    DropdownMenu,
    DropdownMenuContent,
    DropdownMenuItem,
    DropdownMenuSeparator,
    DropdownMenuSub,
    DropdownMenuSubContent,
    DropdownMenuSubTrigger,
} from '../../ui/dropdown';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';
import { Ddl } from '../StudioStructurePanel';
import type { DbObject, ObjectList, ObjectRef, ObjectsApi } from './objectsApi';
import { insertStatement, quoteName, selectQuery, tableName } from './sql';

interface Action {
    label: string;
    icon: ComponentType;
    run?: () => void;
    /** Opens as a submenu instead of running. */
    items?: Action[];
    destructive?: boolean;
    disabled?: boolean;
}

/** `null` draws a separator. */
type Actions = (Action | null)[];

const NOUNS: Record<ObjectRef['kind'], string> = {
    table: 'table',
    view: 'view',
    index: 'index',
    trigger: 'trigger',
    function: 'function',
    procedure: 'procedure',
    column: 'column',
};

type GroupLabel = 'Tables' | 'Views' | 'Indexes' | 'Functions' | 'Triggers';

/** One hue per group, shared by its header and its rows, so kinds tell apart at a glance. */
const GROUPS: Record<GroupLabel, { icon: ComponentType<{ className?: string }>; tone: string }> = {
    Tables: { icon: Table2, tone: 'text-sky-600 dark:text-sky-400' },
    Views: { icon: Eye, tone: 'text-teal-600 dark:text-teal-400' },
    Indexes: { icon: ListTree, tone: 'text-amber-600 dark:text-amber-400' },
    Functions: { icon: SquareFunction, tone: 'text-violet-600 dark:text-violet-400' },
    Triggers: { icon: Zap, tone: 'text-rose-600 dark:text-rose-400' },
};

const STRING_TONE = 'text-sky-700 dark:text-sky-300';
const NUMERIC_TONE = 'text-emerald-700 dark:text-emerald-300';
const TEMPORAL_TONE = 'text-violet-700 dark:text-violet-300';
const BOOLEAN_TONE = 'text-rose-700 dark:text-rose-300';
const STRUCTURED_TONE = 'text-cyan-700 dark:text-cyan-300';
const CONNECTOR_TONE = 'text-muted-foreground italic';

const WORD_TONES = new Map(
    (
        [
            [STRING_TONE, 'character char varchar nchar nvarchar bpchar text tinytext mediumtext longtext citext'],
            [
                NUMERIC_TONE,
                'int int2 int4 int8 integer tinyint smallint mediumint bigint serial smallserial bigserial numeric decimal real float float4 float8 double money',
            ],
            [TEMPORAL_TONE, 'timestamp timestamptz date datetime time timetz interval year'],
            [BOOLEAN_TONE, 'boolean bool'],
            [STRUCTURED_TONE, 'json jsonb uuid bytea blob enum'],
            ['text-teal-700 dark:text-teal-300', 'varying'],
            [CONNECTOR_TONE, 'with without zone precision'],
        ] as const
    ).flatMap(([tone, words]) => words.split(' ').map((word) => [word, tone] as const)),
);

const TYPE_TOKENS = /\s+|\d+|[A-Za-z_]\w*|./g;

function tokenTone(token: string, index: number) {
    if (/^\d/.test(token)) return 'text-amber-700 dark:text-amber-300';
    if (/^[()[\],]/.test(token)) return 'text-muted-foreground/75';
    const word = token.toLowerCase();
    // `time` names a type only when it leads; in `with time zone` it is a connector.
    if (word === 'time' && index > 0) return CONNECTOR_TONE;
    return WORD_TONES.get(word);
}

const ColumnType = memo(function ColumnType({ type }: { type: string }) {
    return (
        <span className="font-mono">
            {Array.from(type.matchAll(TYPE_TOKENS), ({ 0: token, index }) => (
                <span key={index} className={tokenTone(token, index)}>
                    {token}
                </span>
            ))}
        </span>
    );
});

const copyName = async (name: string) => {
    if (await copyText(name)) toast.success('Name copied');
};

const failureText = (failure: unknown) => (failure instanceof Error ? failure.message : 'The request failed.');

const sameSchema = (a?: string | null, b?: string | null) => (a ?? null) === (b ?? null);
const qualifiedName = ({ schema, name }: { schema?: string | null; name: string }) =>
    [schema, name].filter(Boolean).join('.');
const objectKey = ({ kind, schema, table, name, id }: ObjectRef) => JSON.stringify([kind, schema, table, name, id]);

function MenuItems({ actions }: { actions: Actions }) {
    return actions.map((action, index) => {
        if (!action) return <DropdownMenuSeparator key={index} />;
        const content = (
            <>
                <action.icon />
                {action.label}
            </>
        );
        if (action.items) {
            return (
                <DropdownMenuSub key={action.label}>
                    <DropdownMenuSubTrigger>{content}</DropdownMenuSubTrigger>
                    <DropdownMenuSubContent className="min-w-40">
                        <MenuItems actions={action.items} />
                    </DropdownMenuSubContent>
                </DropdownMenuSub>
            );
        }
        return (
            <DropdownMenuItem
                key={action.label}
                variant={action.destructive ? 'destructive' : 'default'}
                disabled={action.disabled}
                onClick={action.run}
            >
                {content}
            </DropdownMenuItem>
        );
    });
}

/** What one row does. Looked up when it is used, so a row's props stay values that can be compared. */
interface RowActions {
    click: (event: MouseEvent) => void;
    toggle?: () => void;
    /** Called as the menu opens. */
    menu?: () => void;
    actions: () => Actions;
}

/** One object for the tree's lifetime, so it never re-renders a row by changing. */
interface RowController {
    click: (id: string, event: MouseEvent) => void;
    toggle: (id: string) => void;
    menu: (id: string) => void;
    actions: (id: string) => Actions;
}

const Row = memo(function Row({
    id,
    controller,
    depth = 0,
    icon: Icon,
    iconTone,
    label,
    title,
    prefix,
    meta,
    current,
    expanded,
    selected,
}: {
    id: string;
    controller: RowController;
    depth?: number;
    icon: ComponentType<{ className?: string }>;
    iconTone?: string;
    label: string;
    title?: string;
    prefix?: string | null;
    meta?: ReactNode;
    current?: boolean;
    /** Left unset for rows with nothing to open. */
    expanded?: boolean;
    /** Part of a multi-selection; left unset for rows that cannot be. */
    selected?: boolean;
}) {
    /** Built when the menu is first asked for: a row never asked has no menu mounted at all. */
    const [actions, setActions] = useState<Actions | null>(null);
    const [menu, setMenu] = useState(false);
    /** Where the pointer asked for the menu; unset when the button or keyboard did. */
    const [point, setPoint] = useState<{ x: number; y: number } | null>(null);
    const trigger = useRef<HTMLButtonElement>(null);
    const openMenu = (at: { x: number; y: number } | null) => {
        setActions(controller.actions(id));
        controller.menu(id);
        setPoint(at);
        setMenu(true);
    };
    return (
        <div
            className={cn(
                'group relative flex items-center rounded-md select-none hover:bg-muted',
                (current || menu) && 'bg-muted',
                selected && 'bg-info/15 hover:bg-info/20 dark:bg-info/20 dark:hover:bg-info/25',
            )}
            style={{ paddingLeft: depth * 12 }}
            onContextMenu={(event) => {
                event.preventDefault();
                // The menu is portalled, yet its events still bubble here.
                if (!event.currentTarget.contains(event.target as Node)) return;
                const { clientX: x, clientY: y } = event;
                const box = event.currentTarget.getBoundingClientRect();
                const inside = x >= box.left && x <= box.right && y >= box.top && y <= box.bottom;
                openMenu(event.button === 2 && inside ? { x, y } : null);
            }}
        >
            {expanded !== undefined ? (
                <button
                    type="button"
                    aria-label={`${expanded ? 'Collapse' : 'Expand'} ${label}`}
                    aria-expanded={expanded}
                    onClick={() => controller.toggle(id)}
                    className="grid h-7 w-5 shrink-0 cursor-pointer place-items-center rounded text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                    <ChevronRight className={cn('size-3 transition-transform', expanded && 'rotate-90')} />
                </button>
            ) : (
                <span className="w-5 shrink-0" />
            )}
            <button
                type="button"
                onClick={(event) => controller.click(id, event)}
                aria-current={current || undefined}
                aria-pressed={selected}
                title={title ?? label}
                className="flex min-w-0 flex-1 cursor-pointer items-center gap-2 rounded-md py-1.5 pr-1 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
                <Icon
                    className={cn('size-3.5 shrink-0', iconTone ? [iconTone, 'opacity-80'] : 'text-muted-foreground')}
                />
                <span className="min-w-0 flex-1 truncate font-mono text-xs">
                    {prefix && <span className="text-muted-foreground">{prefix}.</span>}
                    {label}
                </span>
                {meta && (
                    <span
                        className={cn(
                            'max-w-[45%] shrink-0 truncate text-[11px] text-muted-foreground tabular-nums group-hover:hidden max-lg:mr-6',
                            menu && 'hidden',
                        )}
                    >
                        {meta}
                    </span>
                )}
                <span className={cn('hidden w-5 shrink-0 group-hover:block', menu && 'block', !meta && 'block')} />
            </button>
            <button
                ref={trigger}
                type="button"
                aria-haspopup="menu"
                aria-expanded={menu}
                aria-label={`Actions for ${label}`}
                title="Actions"
                data-popup-open={menu || undefined}
                onClick={() => (menu ? setMenu(false) : openMenu(null))}
                className="absolute inset-y-0 right-1 my-auto grid size-5 cursor-pointer place-items-center rounded text-muted-foreground opacity-0 outline-none group-hover:opacity-100 hover:bg-foreground/10 hover:text-foreground focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50 data-popup-open:opacity-100 max-lg:opacity-100 pointer-coarse:opacity-100"
            >
                <MoreHorizontal className="size-3.5" />
            </button>
            {actions && (
                <DropdownMenu
                    open={menu}
                    onOpenChange={(next, { event }) => {
                        // Pressing this row's own button is left to its click, which closes the menu.
                        if (!next && trigger.current?.contains(event.target as Node)) return;
                        setMenu(next);
                    }}
                    modal={false}
                >
                    <DropdownMenuContent
                        align="start"
                        sideOffset={point ? 2 : 4}
                        anchor={point ? { getBoundingClientRect: () => new DOMRect(point.x, point.y, 0, 0) } : trigger}
                        finalFocus={trigger}
                        className="min-w-44"
                    >
                        <MenuItems actions={actions} />
                    </DropdownMenuContent>
                </DropdownMenu>
            )}
        </div>
    );
});

function Group({
    label,
    count,
    open,
    onToggle,
    children,
}: {
    label: GroupLabel;
    count: string;
    open: boolean;
    onToggle: () => void;
    children: ReactNode;
}) {
    const { icon: Icon, tone } = GROUPS[label];
    return (
        <div>
            <button
                type="button"
                aria-expanded={open}
                onClick={onToggle}
                className="flex h-7 w-full cursor-pointer items-center gap-1 rounded-md pr-2 text-left text-xs font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50"
            >
                <span className="grid w-5 shrink-0 place-items-center">
                    <ChevronRight className={cn('size-3 transition-transform', open && 'rotate-90')} />
                </span>
                <Icon className={cn('mr-1 size-3.5 shrink-0', tone)} />
                <span className="min-w-0 flex-1 truncate">{label}</span>
                <span className="rounded-full bg-foreground/5 px-1.5 text-[10px] leading-4 font-normal tabular-nums">
                    {count}
                </span>
            </button>
            {open && children}
        </div>
    );
}

const Note = ({ children, depth = 1 }: { children: ReactNode; depth?: number }) => (
    <p className="py-1 pr-2 text-[11px] text-muted-foreground" style={{ paddingLeft: depth * 12 + 20 }}>
        {children}
    </p>
);

const copyAction = (name: string): Actions => [{ label: 'Copy name', icon: Copy, run: () => void copyName(name) }];
/** A column only copies its name, which is also the id of its row. */
const COLUMN_ROW: RowController = {
    click: (name) => void copyName(name),
    toggle: () => {},
    menu: () => {},
    actions: copyAction,
};

/** A table's columns, read when it is first opened and again whenever the tree reloads. */
const Columns = memo(function Columns({
    api,
    table,
    version,
}: {
    api: ObjectsApi;
    table: StudioItem;
    version: unknown;
}) {
    const [state, setState] = useState<{ columns?: DbObject[]; error?: string }>({});
    const { name, schema } = table;
    useEffect(() => {
        const controller = new AbortController();
        api.columns({ name, schema }, controller.signal)
            .then((found) => setState({ columns: found.objects }))
            .catch((failure: unknown) => {
                if (!controller.signal.aborted) setState({ error: failureText(failure) });
            });
        return () => controller.abort();
    }, [api, name, schema, version]);

    if (state.error) return <Note depth={2}>{state.error}</Note>;
    if (!state.columns) return <Note depth={2}>Loading…</Note>;
    return state.columns.map((column) => (
        <Row
            key={column.name}
            id={column.name}
            controller={COLUMN_ROW}
            depth={2}
            icon={Columns3}
            label={column.name}
            title={`${column.name} ${column.detail ?? ''}`}
            meta={column.detail && <ColumnType type={column.detail} />}
        />
    ));
});

export interface ObjectTreeProps {
    api: ObjectsApi;
    engine: StudioEngine;
    /** The tables and views loaded so far. */
    items: (StudioItem & { meta?: string })[];
    /** More tables than these exist. */
    more: boolean;
    search: string;
    /** The database on screen, whose name needs no prefix. */
    database: string | null;
    active: StudioItem | null;
    loading: boolean;
    /** Reloads the indexes, functions and triggers when it changes. */
    version: unknown;
    /** Writes are locked, so nothing can be dropped or emptied. */
    locked: boolean;
    onUnlock?: () => void;
    /** A table or view clicked in the tree. */
    onPick: (item: StudioItem) => void;
    /** Browse data, asked for from the menu. */
    onOpen: (item: StudioItem) => void;
    onRefresh: () => void;
    /** Draws the chosen tables; unset where there is no diagram. */
    onDiagram?: (items: StudioItem[]) => void;
    onStructure: (item: StudioItem) => void;
    onDefinitionToQuery: (sql: string) => void;
    /** Reads a table's definition where the server has no lookup for it. */
    tableDefinition?: (item: StudioItem) => Promise<string>;
    /** Called once per batch, with only the objects that changed. */
    onChanged: (action: 'drop' | 'truncate', objects: ObjectRef[]) => void;
}

export const ObjectTree = memo(function ObjectTree({
    api,
    engine,
    items,
    more,
    search,
    database,
    active,
    loading,
    version,
    locked,
    onUnlock,
    onPick,
    onOpen,
    onRefresh,
    onDiagram,
    onStructure,
    onDefinitionToQuery,
    tableDefinition,
    onChanged,
}: ObjectTreeProps) {
    const [open, setOpen] = useState<Record<string, boolean>>({ Tables: true });
    const [list, setList] = useState<(ObjectList & { api: ObjectsApi }) | null>(null);
    const [error, setError] = useState<string | null>(null);
    const [shown, setShown] = useState<{
        object: ObjectRef;
        title: string;
        sql?: string;
        error?: string;
    } | null>(null);
    const [viewing, setViewing] = useState(false);
    const [asked, setAsked] = useState<{ action: 'drop' | 'truncate'; objects: ObjectRef[] } | null>(null);
    const [confirming, setConfirming] = useState(false);
    const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set<string>());
    const [anchor, setAnchor] = useState<string | null>(null);
    const clearSelection = () => setSelected((before) => (before.size ? new Set<string>() : before));

    const selecting = selected.size > 0;
    useEffect(() => {
        if (!selecting) return;
        // Bubbling, so an expanded studio has already seen the selection and stays open.
        const onKey = (event: KeyboardEvent) => {
            if (
                event.key !== 'Escape' ||
                document.querySelector('[role="menu"], [role="dialog"], [role="alertdialog"]')
            )
                return;
            setSelected(new Set<string>());
        };
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
    }, [selecting]);

    useEffect(() => {
        const controller = new AbortController();
        api.list(controller.signal)
            .then((found) => {
                if (controller.signal.aborted) return;
                setList({ ...found, api });
                setError(null);
            })
            .catch((failure: unknown) => {
                if (!controller.signal.aborted) setError(failureText(failure));
            });
        return () => controller.abort();
    }, [api, version]);

    // Another database's objects are never shown while this one's are loading.
    const objects = list?.api === api ? list.objects : [];
    const prefix = (schema?: string | null) => (schema && schema !== 'public' && schema !== database ? schema : null);
    /** Each table's indexes and triggers, so a row never searches the whole list for its own. */
    const byTable = useMemo(() => {
        const found = new Map<string, DbObject[]>();
        for (const object of list?.api === api ? list.objects : []) {
            if (!object.table) continue;
            const key = JSON.stringify([object.schema ?? null, object.table]);
            found.set(key, [...(found.get(key) ?? []), object]);
        }
        return found;
    }, [list, api]);
    /** What the rows on screen do, as of the last render that reached the DOM. */
    const rows = new Map<string, RowActions>();
    const latestRows = useRef(rows);
    useLayoutEffect(() => {
        latestRows.current = rows;
    });
    const [controller] = useState<RowController>(() => ({
        click: (id, event) => latestRows.current.get(id)?.click(event),
        toggle: (id) => latestRows.current.get(id)?.toggle?.(),
        menu: (id) => latestRows.current.get(id)?.menu?.(),
        actions: (id) => latestRows.current.get(id)?.actions() ?? [],
    }));

    const family = sqlFamily(engine);
    const refOf = (item: StudioItem): ObjectRef => ({
        kind: item.type === 'view' ? 'view' : 'table',
        name: item.name,
        schema: item.schema,
    });
    const needle = search.trim().toLowerCase();
    const matches = ({ schema, name }: { schema?: string | null; name: string }) =>
        `${schema ?? ''}.${name}`.toLowerCase().includes(needle);
    const relations = items.filter(matches);
    const tables = relations.filter((item) => item.type !== 'view');
    const views = relations.filter((item) => item.type === 'view');
    const isOpen = (label: GroupLabel) => needle !== '' || Boolean(open[label]);
    /** The rows on screen, in order: a selection never acts on one that search or a closed group hides. */
    const onScreen = [...(isOpen('Tables') ? tables : []), ...(isOpen('Views') ? views : [])];
    const chosen = onScreen.filter((item) => selected.has(objectKey(refOf(item))));

    /** Reads a table's or view's definition from `tableDefinition` where given, else from the server. */
    const readDefinition = (object: ObjectRef, item?: StudioItem) =>
        item && tableDefinition ? tableDefinition(item) : api.definition(object);
    const columnNames = async ({ name, schema }: StudioItem) =>
        (await api.columns({ name, schema }, AbortSignal.timeout(30_000))).objects.map((column) => column.name);
    const starter = (item: StudioItem) =>
        selectQuery(item, family, { filter: null, sort: null, meta: null, limit: 50 });
    const columnSelect = async (item: StudioItem) => {
        const names = (await columnNames(item)).map((column) => quoteName(column, family)).join(', ');
        return `SELECT ${names || '*'} FROM ${tableName(item, family)} LIMIT 50;`;
    };
    const blankInsert = async (item: StudioItem) => {
        const names = await columnNames(item);
        return insertStatement(
            tableName(item, family),
            family,
            names.map((column) => [column, null]),
        );
    };

    const present = (object: ObjectRef, title: string, read: () => Promise<string>) => {
        const request = { object, title };
        setShown(request);
        setViewing(true);
        const settle = (next: { sql?: string; error?: string }) =>
            setShown((current) => (current === request ? { ...request, ...next } : current));
        read().then(
            (sql) => settle({ sql }),
            (failure: unknown) => settle({ error: failureText(failure) }),
        );
    };
    const define = (object: ObjectRef, item?: StudioItem) =>
        present(object, `Definition of this ${NOUNS[object.kind]}`, () => readDefinition(object, item));
    const copy = async (read: () => string | Promise<string>) => {
        try {
            if (await copyText(await read())) toast.success('Copied');
            else toast.error('The clipboard is not available.');
        } catch (failure) {
            toast.error(failureText(failure));
        }
    };
    const copyMenu = (options: [string, () => string | Promise<string>][]): Action => ({
        label: 'Copy',
        icon: Copy,
        items: options.map(([label, read]) => ({
            label,
            icon: label.startsWith('SELECT') ? Database : label.startsWith('DDL') ? FileCode2 : Copy,
            run: () => void copy(read),
        })),
    });
    const refresh: Action = { label: 'Refresh', icon: RefreshCw, run: onRefresh };

    const ask = (action: 'drop' | 'truncate', targets: ObjectRef[]) => {
        setAsked({ action, objects: targets });
        setConfirming(true);
    };
    const plural = (targets: ObjectRef[]) =>
        targets.every((object) => object.kind === 'table') ? 'tables' : 'objects';
    /** One at a time, retrying failures while a pass still drops something, so children go before parents. */
    const dropAll = async (targets: ObjectRef[]) => {
        const done: ObjectRef[] = [];
        let pending = targets;
        let reason = '';
        while (pending.length) {
            const failed: ObjectRef[] = [];
            for (const object of pending) {
                try {
                    await api.drop(object);
                    done.push(object);
                } catch (failure) {
                    failed.push(object);
                    reason = failureText(failure);
                }
            }
            const stuck = failed.length === pending.length;
            pending = failed;
            if (stuck) break;
        }
        if (pending.length) toast.error(`${done.length} dropped, ${pending.length} failed: ${reason}`);
        else toast.success(`${done.length} ${plural(targets)} dropped`);
        return done;
    };
    const act = async () => {
        if (!asked) return;
        const { action, objects: targets } = asked;
        let done = targets;
        if (targets.length > 1) {
            done = await dropAll(targets);
        } else {
            const [object] = targets;
            try {
                await (action === 'drop' ? api.drop(object) : api.truncate(object));
                toast.success(action === 'drop' ? `${object.name} dropped` : `${object.name} emptied`);
            } catch (failure) {
                toast.error(failureText(failure));
                return;
            }
        }
        if (!done.length) return;
        if (action === 'drop') {
            const gone = new Set(done.map(objectKey));
            setSelected((before) => new Set([...before].filter((key) => !gone.has(key))));
        }
        onChanged(action, done);
    };

    const unlock: Actions = locked && onUnlock ? [{ label: 'Unlock writes', icon: LockOpen, run: onUnlock }] : [];
    const destructive = (object: ObjectRef, droppable: boolean): Actions => {
        if (!droppable) return [];
        const found: Actions = [null, ...unlock];
        if (object.kind === 'table') {
            found.push({
                label: engine === 'libsql' ? 'Delete all rows' : 'Truncate table',
                icon: Eraser,
                destructive: true,
                disabled: locked,
                run: () => ask('truncate', [object]),
            });
        }
        found.push({
            label: `Drop ${NOUNS[object.kind]}`,
            icon: Trash2,
            destructive: true,
            disabled: locked,
            run: () => ask('drop', [object]),
        });
        return found;
    };

    const relationActions = (item: StudioItem, object: ObjectRef): Actions => {
        const view = object.kind === 'view';
        const generate = (label: string, read: () => Promise<string>): Action => ({
            label,
            icon: FileCode2,
            run: () => present(object, `Generated ${label}`, read),
        });
        const actions: Actions = [
            { label: 'Browse data', icon: TableProperties, run: () => onOpen(item) },
            { label: 'Structure', icon: ListTree, run: () => onStructure(item) },
            { label: 'Open in query', icon: Database, run: () => onDefinitionToQuery(starter(item)) },
            null,
        ];
        if (!view && onDiagram) actions.push({ label: 'Show diagram', icon: Workflow, run: () => onDiagram([item]) });
        actions.push(
            { label: view ? 'View definition' : 'View DDL', icon: FileCode2, run: () => define(object, item) },
            {
                label: 'Generate SQL',
                icon: SquareFunction,
                items: [
                    generate('SELECT', () => columnSelect(item)),
                    ...(view ? [] : [generate('INSERT', () => blankInsert(item))]),
                    generate('CREATE', () => readDefinition(object, item)),
                ],
            },
            copyMenu([
                ['Name', () => object.name],
                ['Qualified name', () => qualifiedName(object)],
                ['SELECT', () => starter(item)],
                ['DDL', () => readDefinition(object, item)],
            ]),
            null,
            refresh,
            ...destructive(object, true),
        );
        return actions;
    };

    const selectionActions = (): Actions => {
        const targets = chosen.map(refOf);
        const diagrammed = chosen.filter((item) => item.type !== 'view');
        const lines = (line: (item: StudioItem) => string) => () => chosen.map(line).join('\n');
        const actions: Actions = [];
        if (onDiagram && diagrammed.length) {
            actions.push(
                { label: `Show diagram (${diagrammed.length})`, icon: Workflow, run: () => onDiagram(diagrammed) },
                null,
            );
        }
        actions.push(
            copyMenu([
                ['Names', lines((item) => item.name)],
                ['Qualified names', lines(qualifiedName)],
                ['SELECTs', lines(starter)],
                [
                    'DDL',
                    async () => {
                        const found: string[] = [];
                        for (const item of chosen) found.push(await readDefinition(refOf(item), item));
                        return found.join('\n\n');
                    },
                ],
            ]),
            refresh,
            { label: 'Clear selection', icon: X, run: clearSelection },
            null,
            ...unlock,
            {
                label: `Drop ${targets.length} ${plural(targets)}`,
                icon: Trash2,
                destructive: true,
                disabled: locked,
                run: () => ask('drop', targets),
            },
        );
        return actions;
    };

    const select = (event: MouseEvent, item: StudioItem, key: string) => {
        if (event.shiftKey) {
            const keys = onScreen.map((entry) => objectKey(refOf(entry)));
            const from = keys.indexOf(anchor ?? '');
            const to = keys.indexOf(key);
            if (from < 0) setAnchor(key);
            setSelected(new Set(from < 0 ? [key] : keys.slice(Math.min(from, to), Math.max(from, to) + 1)));
            return;
        }
        setAnchor(key);
        if (event.ctrlKey || event.metaKey) {
            const next = new Set(selected);
            if (!next.delete(key)) next.add(key);
            setSelected(next);
            return;
        }
        clearSelection();
        onPick(item);
    };

    const relationRow = (item: StudioItem & { meta?: string }, view: boolean) => {
        const object: ObjectRef = { kind: view ? 'view' : 'table', name: item.name, schema: item.schema };
        const key = objectKey(object);
        const expanded = !view && Boolean(open[key]);
        const current = active !== null && active.name === item.name && sameSchema(active.schema, item.schema);
        const children = byTable.get(JSON.stringify([item.schema ?? null, item.name])) ?? [];
        const picked = selected.has(key);
        rows.set(key, {
            click: (event) => select(event, item, key),
            toggle: view ? undefined : () => setOpen({ ...open, [key]: !expanded }),
            menu: picked ? undefined : clearSelection,
            actions: () => (picked && chosen.length > 1 ? selectionActions() : relationActions(item, object)),
        });
        return (
            <div key={key}>
                <Row
                    id={key}
                    controller={controller}
                    depth={1}
                    icon={GROUPS[view ? 'Views' : 'Tables'].icon}
                    iconTone={GROUPS[view ? 'Views' : 'Tables'].tone}
                    label={item.name}
                    prefix={prefix(item.schema)}
                    title={item.schema ? `${item.schema}.${item.name}` : item.name}
                    meta={item.meta}
                    current={current}
                    selected={picked}
                    expanded={view ? undefined : expanded}
                />
                {expanded && (
                    <>
                        <Columns api={api} table={item} version={version} />
                        {children.map((child) => objectRow(child, 2))}
                    </>
                )}
            </div>
        );
    };

    const objectRow = (object: DbObject, depth: number) => {
        const group =
            GROUPS[object.kind === 'index' ? 'Indexes' : object.kind === 'trigger' ? 'Triggers' : 'Functions'];
        const routine = object.kind === 'function' || object.kind === 'procedure';
        const table = routine ? null : object.table;
        const menu = () => {
            const actions: Actions = [];
            if (table) {
                const item = items.find((entry) => entry.name === table && sameSchema(entry.schema, object.schema));
                actions.push({
                    label: 'Open table',
                    icon: TableProperties,
                    run: () => onOpen(item ?? { name: table, schema: object.schema }),
                });
            }
            actions.push(
                { label: 'View definition', icon: FileCode2, run: () => define(object) },
                copyMenu([
                    ['Name', () => object.name],
                    ...(routine ? [['Qualified name', () => qualifiedName(object)] as [string, () => string]] : []),
                    ['Definition', () => readDefinition(object)],
                ]),
                null,
                refresh,
                ...destructive(object, object.droppable),
            );
            return actions;
        };
        const key = objectKey(object);
        rows.set(key, { click: () => define(object), menu: clearSelection, actions: menu });
        return (
            <Row
                key={key}
                id={key}
                controller={controller}
                depth={depth}
                icon={group.icon}
                iconTone={group.tone}
                label={object.name}
                prefix={depth === 1 ? prefix(object.schema) : null}
                title={routine ? `${object.name}(${object.detail ?? ''})` : object.name}
                meta={depth === 1 ? (routine ? object.detail && `(${object.detail})` : object.table) : null}
            />
        );
    };

    const groups: { label: GroupLabel; rows: ReactNode[]; partial: boolean }[] = [
        {
            label: 'Tables',
            rows: tables.map((item) => relationRow(item, false)),
            partial: more,
        },
        {
            label: 'Views',
            rows: views.map((item) => relationRow(item, true)),
            partial: more,
        },
        ...[
            { label: 'Indexes' as const, kinds: ['index'] },
            ...(engine === 'libsql' ? [] : [{ label: 'Functions' as const, kinds: ['function', 'procedure'] }]),
            { label: 'Triggers' as const, kinds: ['trigger'] },
        ].map(({ label, kinds }) => ({
            label,
            rows: objects
                .filter((object) => kinds.includes(object.kind) && matches(object))
                .map((object) => objectRow(object, 1)),
            partial: list?.truncated ?? false,
        })),
    ];
    const visible = needle ? groups.filter((group) => group.rows.length) : groups;
    const problems = [error, ...(list?.api === api ? list.warnings : [])].filter(Boolean);
    const targets = asked?.objects ?? [];
    const several = targets.length > 1;
    const target = targets[0];
    const noun = target ? NOUNS[target.kind] : '';
    const qualified = target ? qualifiedName(target) : '';
    const batch = `${targets.length} ${plural(targets)}`;

    return (
        <>
            {visible.map(({ label, rows, partial }) => (
                <Group
                    key={label}
                    label={label}
                    count={`${rows.length}${partial ? '+' : ''}`}
                    open={isOpen(label)}
                    onToggle={() => setOpen({ ...open, [label]: !open[label] })}
                >
                    {rows.length ? rows : <Note>{loading ? 'Loading…' : 'None'}</Note>}
                </Group>
            ))}
            {!visible.length && <p className="px-2 py-6 text-center text-xs text-muted-foreground">No matches.</p>}
            {problems.map((problem) => (
                <p key={problem} role="alert" className="flex gap-1.5 px-2 py-1 text-[11px] text-destructive">
                    <TriangleAlert className="mt-px size-3 shrink-0" />
                    <span className="min-w-0 break-words">{problem}</span>
                </p>
            ))}

            {selecting && <span data-tree-selection hidden />}

            <ConfirmDialog
                open={confirming}
                onClose={() => setConfirming(false)}
                onConfirm={() => void act()}
                title={
                    several
                        ? `Drop ${batch}?`
                        : asked?.action === 'truncate'
                          ? `Delete all rows of table “${qualified}”?`
                          : `Drop ${noun} “${qualified}”?`
                }
                description={
                    several
                        ? 'These are permanently deleted, with their rows, indexes and triggers. They are dropped one at a time, so some may succeed while others fail. This cannot be undone.'
                        : asked?.action === 'truncate'
                          ? 'Every row in this table is permanently deleted. The table itself stays. This cannot be undone.'
                          : target?.kind === 'table'
                            ? 'The table, its rows, indexes and triggers are permanently deleted. This cannot be undone.'
                            : `This ${noun} is permanently removed from the database. This cannot be undone.`
                }
                typeToConfirm={several ? `drop ${batch}` : undefined}
                confirmLabel={
                    several ? `Drop ${batch}` : asked?.action === 'truncate' ? 'Delete all rows' : `Drop ${noun}`
                }
            >
                {several && (
                    <ul className="mt-3 max-h-40 overflow-auto rounded-md border border-border/60 bg-muted/40 px-2.5 py-1.5 font-mono text-xs break-all">
                        {targets.map((object) => (
                            <li key={objectKey(object)}>{qualifiedName(object)}</li>
                        ))}
                    </ul>
                )}
            </ConfirmDialog>

            <Sheet open={viewing} onOpenChange={setViewing}>
                <SheetContent side="right" className="w-full sm:max-w-xl">
                    <SheetHeader>
                        <SheetTitle className="truncate font-mono">{shown?.object.name}</SheetTitle>
                        <SheetDescription>{shown?.title}</SheetDescription>
                    </SheetHeader>
                    <div className="min-h-0 flex-1 overflow-auto p-4">
                        {shown?.error ? (
                            <p role="alert" className="text-xs break-words text-destructive">
                                {shown.error}
                            </p>
                        ) : shown?.sql === undefined ? (
                            <Loader2 aria-label="Loading" className="size-4 animate-spin text-muted-foreground" />
                        ) : (
                            <Ddl engine={engine} value={shown.sql} />
                        )}
                    </div>
                    <SheetFooter>
                        <Button
                            variant="outline"
                            size="sm"
                            disabled={!shown?.sql}
                            onClick={() => {
                                onDefinitionToQuery(shown?.sql ?? '');
                                setViewing(false);
                            }}
                        >
                            <FileCode2 />
                            Open in query
                        </Button>
                        <Button
                            variant="outline"
                            size="sm"
                            disabled={!shown?.sql}
                            onClick={async () => {
                                if (await copyText(shown?.sql ?? '')) toast.success('Copied');
                            }}
                        >
                            <Copy />
                            Copy
                        </Button>
                    </SheetFooter>
                </SheetContent>
            </Sheet>
        </>
    );
});
