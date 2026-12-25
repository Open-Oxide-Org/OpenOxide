import { closeCompletion } from '@codemirror/autocomplete';
import { EditorView } from '@codemirror/view';
import { Head, router } from '@inertiajs/react';
import {
    Copy,
    Eye,
    EyeOff,
    History,
    KeyRound,
    ListTree,
    Loader2,
    LockOpen,
    Maximize2,
    Minimize2,
    Play,
    RefreshCw,
    Search,
    SquareTerminal,
    Table2,
    TriangleAlert,
    X,
} from 'lucide-react';
import {
    type ComponentProps,
    type KeyboardEvent,
    type PointerEvent,
    type ReactNode,
    type RefObject,
    useCallback,
    useEffect,
    useRef,
    useState,
} from 'react';
import { SectionHeader } from '../components/ListKit';
import { type View, ViewTabs, ViewTabsSpace } from '../components/services/DatabaseStudioTab';
import { Badge, Block, Ddl, Empty, Grid, KEY_TONES } from '../components/services/StudioStructurePanel';
import { JsonCode, JsonInline } from '../components/shared/JsonCode';
import { Button } from '../components/ui/button';
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '../components/ui/dropdown';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../components/ui/sheet';
import {
    DataTable,
    PaginationFooter,
    TableEmpty,
    TableFooter,
    Td,
    Th,
    Tr,
    usePagination,
} from '../components/ui/table';
import { YamlCodeEditor } from '../components/YamlCodeEditor';
import { copyText } from '../lib/clipboard';
import { csrfToken } from '../lib/csrfToken';
import { errorMessage } from '../lib/errorMessage';
import { createColumnCache, type StudioCatalog, studioCompletionSource } from '../lib/studioCompletion';
import { toast } from '../lib/toast';
import { cn } from '../lib/utils';

type Cell = string | number | null | { blob: string; size: number };

interface TableSummary {
    name: string;
    kind: string;
    rows: number;
}

interface ColumnInfo {
    cid: number;
    name: string;
    type: string;
    notnull: boolean;
    default: string | null;
    pk: number;
}

interface IndexInfo {
    name: string;
    unique: boolean;
    origin: string;
    columns: string[];
}

interface ForeignKeyInfo {
    from: string;
    table: string;
    to: string | null;
}

interface TableData {
    name: string;
    columns: ColumnInfo[];
    indexes: IndexInfo[];
    foreignKeys: ForeignKeyInfo[];
    ddl: string | null;
    rows: Cell[][];
    total: number;
    page: number;
    perPage: number;
}

interface QueryResult {
    kind: 'rows' | 'statement' | 'error';
    columns: string[];
    rows: Cell[][];
    affected?: number;
    truncated?: boolean;
    error?: string;
    elapsedMs: number;
}

interface GridColumn {
    name: string;
    type?: string;
    pk?: boolean;
}

interface InspectedCell {
    column: string;
    row: number;
    value: Cell;
}

interface Sort {
    column: string;
    dir: 'asc' | 'desc';
}

const HISTORY_KEY = 'openoxide.devdb.history';
const DRAFT_KEY = `${HISTORY_KEY}.draft`;
const DEFAULT_SQL = "SELECT name, type FROM sqlite_master\nWHERE type IN ('table', 'view')\nORDER BY name;";

const EDITOR_HEIGHT = 160;
const EDITOR_MIN_HEIGHT = 66;
/** Toolbar, drag handle and enough of the results to stay usable. */
const RESERVED_HEIGHT = 220;
const EDITOR_HEIGHT_KEY = 'openoxide.devdb.editor-height';

/** CodeMirror ships its own theme, so these need to outrank it. */
const editorChrome = cn(
    '[&_.cm-editor]:text-[13px]! [&_.cm-scroller]:leading-[22px]! [&_.cm-content]:py-2!',
    '[&_.cm-foldGutter]:hidden! [&_.cm-placeholder]:font-normal [&_.cm-placeholder]:text-muted-foreground/60',
    '[&_.cm-lineNumbers_.cm-gutterElement]:min-w-11! [&_.cm-lineNumbers_.cm-gutterElement]:pr-3!',
    '[&_.cm-editor:not(.cm-focused)_.cm-activeLine]:bg-transparent!',
    '[&_.cm-editor:not(.cm-focused)_.cm-activeLineGutter]:bg-transparent!',
);

/** Tables sit inside the workspace frame, so they drop their own card. */
const flush = 'rounded-none border-0 bg-transparent';

const formatter = new Intl.NumberFormat();
const rowCount = (count: number) => `${formatter.format(count)} ${count === 1 ? 'row' : 'rows'}`;

function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

function cellText(value: Cell): string {
    if (value === null) return 'NULL';
    if (typeof value === 'object') return `<blob ${formatBytes(value.size)}>`;
    return String(value);
}

/** Objects and arrays stored as JSON text. */
function jsonValue(value: Cell): object | null {
    if (typeof value !== 'string' || value.length > 200_000 || !/^\s*[{[]/.test(value)) return null;
    try {
        const parsed: unknown = JSON.parse(value);
        return parsed !== null && typeof parsed === 'object' ? parsed : null;
    } catch {
        return null;
    }
}

async function api<T>(url: string, init?: RequestInit): Promise<T> {
    const response = await fetch(url, {
        ...init,
        headers: {
            Accept: 'application/json',
            'Content-Type': 'application/json',
            'X-XSRF-TOKEN': csrfToken(),
        },
        credentials: 'same-origin',
    });
    const data: unknown = await response.json().catch(() => null);
    if (!response.ok || data === null) {
        throw new Error(errorMessage(data) ?? `Request failed (${response.status}).`);
    }
    return data as T;
}

const failureText = (failure: unknown) =>
    failure instanceof TypeError || !(failure instanceof Error) ? 'The panel could not be reached.' : failure.message;

const runSql = (sql: string) => api<QueryResult>('/dev/db/query', { method: 'POST', body: JSON.stringify({ sql }) });

function isEncrypted(value: Cell): value is string {
    if (typeof value !== 'string' || value.length < 40 || !/^[A-Za-z0-9+/]+=*$/.test(value)) return false;
    try {
        const payload = JSON.parse(atob(value)) as Record<string, unknown>;
        return typeof payload.iv === 'string' && typeof payload.value === 'string' && typeof payload.mac === 'string';
    } catch {
        return false;
    }
}

const decrypted = new Map<string, string>();

/** Dev-only: one click decrypts a stored cell through the server; click again to mask it. */
function useDecrypt(value: Cell) {
    const encrypted = isEncrypted(value);
    const [revealedValue, setRevealedValue] = useState<string | null>(null);
    const revealed = encrypted && revealedValue === value;
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string | null>(null);

    const toggle = useCallback(async () => {
        if (!encrypted) return;
        if (revealed) return setRevealedValue(null);
        if (!decrypted.has(value)) {
            setBusy(true);
            try {
                const result = await api<{ ok: boolean; plaintext?: string; error?: string }>('/dev/db/decrypt', {
                    method: 'POST',
                    body: JSON.stringify({ value }),
                });
                if (!result.ok) throw new Error(result.error ?? 'Could not decrypt');
                decrypted.set(value, result.plaintext ?? '');
            } catch (e) {
                setError(e instanceof Error ? e.message : 'Could not decrypt');
                return;
            } finally {
                setBusy(false);
            }
        }
        setError(null);
        setRevealedValue(value);
    }, [encrypted, revealed, value]);

    return { encrypted, revealed, busy, error, plaintext: encrypted ? decrypted.get(value) : undefined, toggle };
}

function DecryptButton({ state }: { state: ReturnType<typeof useDecrypt> }) {
    const Icon = state.busy ? Loader2 : state.revealed ? EyeOff : LockOpen;
    const label = state.revealed ? 'Hide decrypted value' : 'Decrypt value';
    return (
        <button
            type="button"
            aria-label={label}
            title={state.error ?? label}
            disabled={state.busy}
            onClick={() => void state.toggle()}
            className={cn(
                'grid size-5 shrink-0 cursor-pointer place-items-center rounded text-muted-foreground outline-none hover:bg-foreground/10 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50',
                state.error && 'text-destructive hover:text-destructive',
            )}
        >
            <Icon className={cn('size-3.5', state.busy && 'animate-spin')} />
        </button>
    );
}

function CellValue({ value }: { value: Cell }) {
    if (value === null) return <span className="text-muted-foreground/60 italic">NULL</span>;
    if (typeof value === 'object')
        return <span className="text-muted-foreground">blob · {formatBytes(value.size)}</span>;
    if (typeof value === 'number') return <span className="text-sky-700 dark:text-sky-300">{value}</span>;
    const json = jsonValue(value);
    return json ? <JsonInline value={JSON.stringify(json)} /> : <span>{value}</span>;
}

function GridCell({ value, onInspect }: { value: Cell; onInspect: () => void }) {
    const decrypt = useDecrypt(value);
    return (
        <Td mono height={36}>
            {decrypt.encrypted && <DecryptButton state={decrypt} />}
            <button
                type="button"
                onClick={onInspect}
                className={cn(
                    'block w-full cursor-pointer truncate text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
                    decrypt.encrypted && !decrypt.revealed && 'text-muted-foreground',
                )}
            >
                <CellValue value={decrypt.revealed ? (decrypt.plaintext ?? '') : value} />
            </button>
        </Td>
    );
}

function CellSheet({ cell, onClose }: { cell: InspectedCell | null; onClose: () => void }) {
    // Kept after closing so the panel still has content while it slides out.
    const [shown, setShown] = useState(cell);
    if (cell && cell !== shown) setShown(cell);
    const stored = shown?.value ?? null;
    const decrypt = useDecrypt(stored);
    const value = decrypt.revealed ? (decrypt.plaintext ?? '') : stored;
    const json = jsonValue(value);
    const text = json ? JSON.stringify(json, null, 2) : cellText(value);
    const kind = json ? 'JSON' : value === null ? 'null' : typeof value === 'object' ? 'blob' : typeof value;

    return (
        <Sheet open={cell !== null} onOpenChange={(open) => !open && onClose()}>
            <SheetContent side="right" className="w-full sm:max-w-xl">
                <SheetHeader>
                    <SheetTitle className="truncate font-mono">{shown?.column}</SheetTitle>
                    <SheetDescription>
                        Row {formatter.format((shown?.row ?? 0) + 1)} · {kind}
                        {typeof value === 'string' && ` · ${formatter.format(value.length)} characters`}
                    </SheetDescription>
                </SheetHeader>
                {json ? (
                    <JsonCode value={text} className="min-h-0 flex-1" />
                ) : (
                    <pre
                        className={cn(
                            'min-h-0 flex-1 overflow-auto p-6 font-mono text-xs leading-5 break-all whitespace-pre-wrap',
                            value === null && 'text-muted-foreground italic',
                        )}
                    >
                        {text}
                    </pre>
                )}
                <SheetFooter>
                    {decrypt.error && <p className="mr-auto text-xs text-destructive">{decrypt.error}</p>}
                    {decrypt.encrypted && (
                        <Button
                            variant="outline"
                            size="sm"
                            disabled={decrypt.busy}
                            onClick={() => void decrypt.toggle()}
                        >
                            {decrypt.busy ? (
                                <Loader2 className="animate-spin" />
                            ) : decrypt.revealed ? (
                                <EyeOff />
                            ) : (
                                <LockOpen />
                            )}
                            {decrypt.revealed ? 'Hide' : 'Decrypt'}
                        </Button>
                    )}
                    <Button
                        variant="outline"
                        size="sm"
                        onClick={async () => {
                            if (await copyText(text)) toast.success('Copied');
                        }}
                    >
                        <Copy />
                        Copy
                    </Button>
                </SheetFooter>
            </SheetContent>
        </Sheet>
    );
}

/** Room for the name, its type and the sort arrow. */
function columnWidth({ name, type = '' }: GridColumn): number {
    const base = /INT|REAL|BOOL|NUM/i.test(type) ? 120 : 200;
    return Math.round(Math.min(360, Math.max(base, (name.length + type.length) * 7.5 + 72)));
}

const NUMBER_WIDTH = 72;

function RowsTable({
    columns,
    rows,
    offset,
    sort,
    onSort,
    footer,
    storageKey,
}: {
    columns: GridColumn[];
    rows: Cell[][];
    offset: number;
    sort?: Sort | null;
    onSort?: (column: string) => void;
    footer: ReactNode;
    storageKey?: string;
}) {
    const [cell, setCell] = useState<InspectedCell | null>(null);
    const widths = columns.map(columnWidth);

    return (
        <>
            <DataTable
                className={flush}
                storageKey={storageKey}
                minWidth={widths.reduce((sum, width) => sum + width, NUMBER_WIDTH)}
                head={
                    <>
                        <Th first width={NUMBER_WIDTH} icon={<></>}>
                            <span>#</span>
                        </Th>
                        {columns.map((column, index) => (
                            <Th
                                key={index}
                                // The last column takes the spare width, so the others keep theirs.
                                width={index === columns.length - 1 ? undefined : widths[index]}
                                icon={
                                    column.pk ? (
                                        <KeyRound
                                            aria-label="Primary key"
                                            className="size-3 shrink-0 text-muted-foreground"
                                        />
                                    ) : (
                                        <></>
                                    )
                                }
                                sorted={sort?.column === column.name ? sort.dir : undefined}
                                onSort={onSort && (() => onSort(column.name))}
                            >
                                <span className="font-mono text-foreground">{column.name}</span>
                                {column.type && (
                                    <span className="ml-1.5 font-mono text-[10px] text-muted-foreground/80 uppercase">
                                        {column.type}
                                    </span>
                                )}
                            </Th>
                        ))}
                    </>
                }
                footer={footer}
            >
                {rows.map((row, rowIndex) => (
                    <Tr key={offset + rowIndex}>
                        <Td first muted mono height={36}>
                            {offset + rowIndex + 1}
                        </Td>
                        {row.map((value, index) => (
                            <GridCell
                                key={index}
                                value={value}
                                onInspect={() =>
                                    setCell({ column: columns[index]?.name ?? '', row: offset + rowIndex, value })
                                }
                            />
                        ))}
                    </Tr>
                ))}
            </DataTable>
            <CellSheet cell={cell} onClose={() => setCell(null)} />
        </>
    );
}

function ErrorBanner({ message }: { message: string }) {
    return (
        <div
            role="alert"
            className="m-3 flex items-start gap-2 overflow-y-auto rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
            <TriangleAlert className="mt-px size-3.5 shrink-0" />
            <span className="min-w-0 font-mono break-words whitespace-pre-wrap">{message}</span>
        </div>
    );
}

function Loading({ label }: { label: string }) {
    return (
        <TableEmpty
            className={cn('min-h-0 flex-1 py-8', flush)}
            icon={<Loader2 className="size-6 animate-spin" />}
            title={label}
        />
    );
}

function SearchRow({
    value,
    onChange,
    placeholder,
    label,
}: {
    value: string;
    onChange: (value: string) => void;
    placeholder: string;
    label: string;
}) {
    const input = useRef<HTMLInputElement>(null);
    return (
        <div className="relative flex h-8 shrink-0 border-b border-border/60 transition-[color,box-shadow] has-[input:focus-visible]:border-ring has-[input:focus-visible]:ring-2 has-[input:focus-visible]:ring-ring/25 has-[input:focus-visible]:ring-inset">
            <Search className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <input
                ref={input}
                type="search"
                value={value}
                onChange={(event) => onChange(event.target.value)}
                placeholder={placeholder}
                aria-label={label}
                spellCheck={false}
                autoComplete="off"
                className="h-full min-w-0 flex-1 bg-transparent pr-2 pl-8.5 text-xs outline-none placeholder:text-muted-foreground/80 [&::-webkit-search-cancel-button]:hidden"
            />
            {value && (
                <button
                    type="button"
                    className="flex w-9 shrink-0 cursor-pointer items-center justify-center text-muted-foreground transition-colors outline-none hover:bg-muted/60 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                    aria-label="Clear search"
                    title="Clear search"
                    onClick={() => {
                        onChange('');
                        input.current?.focus();
                    }}
                >
                    <X className="size-3.5" />
                </button>
            )}
        </div>
    );
}

function Explorer({
    tables,
    selected,
    refreshing,
    onRefresh,
    onPick,
    onInspect,
}: {
    tables: TableSummary[];
    selected: string | null;
    refreshing: boolean;
    onRefresh: () => void;
    onPick: (name: string) => void;
    onInspect: (name: string) => void;
}) {
    const [search, setSearch] = useState('');
    const needle = search.trim().toLowerCase();
    const visible = tables.filter((table) => table.name.toLowerCase().includes(needle));
    const current = useRef<HTMLDivElement>(null);
    useEffect(() => {
        current.current?.scrollIntoView({ block: 'nearest' });
    }, [selected]);

    return (
        <aside className="flex max-h-72 min-h-0 shrink-0 flex-col border-b border-border/60 bg-muted/30 lg:max-h-none lg:w-64 lg:border-r lg:border-b-0">
            <div className="flex h-9 shrink-0 items-stretch border-b border-border/60 bg-muted/30">
                <div className="flex min-w-0 flex-1 items-center gap-2 pr-2 pl-3">
                    <span className="truncate text-xs font-medium">Tables</span>
                    <span className="text-[11px] text-muted-foreground tabular-nums">{tables.length}</span>
                </div>
                <button
                    type="button"
                    className="flex w-9 shrink-0 cursor-pointer items-center justify-center border-l border-border/60 text-muted-foreground transition-colors outline-none hover:bg-muted/60 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:ring-inset"
                    aria-label="Refresh tables"
                    aria-busy={refreshing}
                    title={refreshing ? 'Refreshing…' : 'Refresh tables'}
                    onClick={onRefresh}
                >
                    <RefreshCw className={cn('size-3.5', refreshing && 'animate-spin')} />
                </button>
            </div>
            <SearchRow value={search} onChange={setSearch} placeholder="Search tables…" label="Search tables" />
            <div className="min-h-0 flex-1 overflow-y-auto p-1">
                {visible.map((table) => {
                    const active = table.name === selected;
                    const Icon = table.kind === 'view' ? Eye : Table2;
                    return (
                        <div
                            key={table.name}
                            ref={active ? current : undefined}
                            className={cn('group relative rounded-md hover:bg-muted', active && 'bg-muted')}
                        >
                            <button
                                type="button"
                                onClick={() => onPick(table.name)}
                                aria-current={active || undefined}
                                title={table.name}
                                className="flex w-full cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                                <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                                <span className="min-w-0 flex-1 truncate font-mono text-xs">{table.name}</span>
                                <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums group-hover:opacity-0 group-has-[[data-inspect]:focus-visible]:opacity-0">
                                    {formatter.format(table.rows)}
                                </span>
                            </button>
                            {/* Takes the place of the row count while the row is hovered. */}
                            <button
                                type="button"
                                data-inspect
                                onClick={() => onInspect(table.name)}
                                aria-label={`Structure of ${table.name}`}
                                title="Structure"
                                className="absolute inset-y-0 right-1 my-auto grid size-5 cursor-pointer place-items-center rounded text-muted-foreground opacity-0 outline-none group-hover:opacity-100 hover:bg-foreground/10 hover:text-foreground focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50 pointer-coarse:hidden"
                            >
                                <ListTree className="size-3.5" />
                            </button>
                        </div>
                    );
                })}
                {visible.length === 0 && (
                    <p className="px-2 py-6 text-center text-xs text-muted-foreground">No tables found.</p>
                )}
            </div>
        </aside>
    );
}

/** Fades a view in as it is shown. Opacity alone, so nothing the editor or tables measure ever moves. */
const reveal = 'transition-opacity duration-150 motion-reduce:transition-none starting:opacity-0';

function ToolButton({ label, ...props }: ComponentProps<typeof Button> & { label: string }) {
    return (
        <Button
            variant="ghost"
            size="icon-sm"
            className="text-muted-foreground [&_svg]:size-3.5"
            aria-label={label}
            title={label}
            {...props}
        />
    );
}

function Toolbar({ expand, children, actions }: { expand: ReactNode; children?: ReactNode; actions?: ReactNode }) {
    return (
        <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-1.5 sm:gap-x-3 gap-y-1 border-b border-border/60 bg-muted/30 px-2 py-0.5 text-xs text-muted-foreground tabular-nums">
            <ViewTabsSpace />
            {children}
            <div className="ml-auto flex shrink-0 items-center gap-0.5 sm:gap-1.5">
                {actions}
                {expand}
            </div>
        </div>
    );
}

function StructureView({ data, onJump }: { data: TableData; onJump: (name: string) => void }) {
    const references = new Map(data.foreignKeys.map((key) => [key.from, key]));
    const unique = new Set(
        data.indexes.filter((index) => index.unique && index.columns.length === 1).map((index) => index.columns[0]),
    );
    const ddl = data.ddl;

    return (
        <div className={cn('min-h-0 flex-1 space-y-4 overflow-y-auto p-3', reveal)}>
            <Grid
                title="Columns"
                section={{ data: data.columns }}
                empty="This table has no columns."
                head={['Name', 'Type', 'Nullable', 'Default', 'References']}
                row={(column) => {
                    const reference = references.get(column.name);
                    return [
                        <span className="flex items-center gap-1.5 whitespace-nowrap">
                            {column.name}
                            {column.pk > 0 ? (
                                <Badge className={KEY_TONES.PK}>PK</Badge>
                            ) : (
                                unique.has(column.name) && <Badge className={KEY_TONES.UNI}>UNI</Badge>
                            )}
                        </span>,
                        <span className="text-sky-700 dark:text-sky-300">{column.type || 'any'}</span>,
                        <span className={column.notnull ? 'text-muted-foreground' : undefined}>
                            {column.notnull ? 'NO' : 'YES'}
                        </span>,
                        column.default === null ? (
                            <Empty />
                        ) : (
                            <span className="block max-w-64 break-words">{column.default}</span>
                        ),
                        reference ? (
                            <button
                                type="button"
                                title={`Inspect ${reference.table}`}
                                onClick={() => onJump(reference.table)}
                                className="cursor-pointer rounded-sm text-left text-sky-700 underline decoration-dotted underline-offset-2 outline-none hover:decoration-solid focus-visible:ring-2 focus-visible:ring-ring/50 dark:text-sky-300"
                            >
                                {reference.table}.{reference.to ?? 'id'}
                            </button>
                        ) : (
                            <Empty />
                        ),
                    ];
                }}
            />
            <Grid
                title="Indexes"
                section={{ data: data.indexes }}
                empty="This table has no indexes."
                head={['Index name', 'Unique', 'Columns', 'Origin']}
                row={(index) => [
                    <span className="whitespace-nowrap">{index.name}</span>,
                    index.unique ? (
                        <Badge className={KEY_TONES[index.origin === 'pk' ? 'PK' : 'UNI']}>UNIQUE</Badge>
                    ) : (
                        <Empty />
                    ),
                    index.columns.join(', '),
                    <span className="whitespace-nowrap text-muted-foreground">
                        {index.origin === 'pk' ? 'primary key' : index.origin === 'u' ? 'constraint' : 'created'}
                    </span>,
                ]}
            />
            {ddl && (
                <Block
                    title="DDL"
                    actions={
                        <ToolButton
                            label="Copy DDL"
                            size="icon-xs"
                            onClick={async () => {
                                if (await copyText(ddl)) toast.success('DDL copied');
                            }}
                        >
                            <Copy />
                        </ToolButton>
                    }
                >
                    <Ddl engine="libsql" value={ddl} />
                </Block>
            )}
        </div>
    );
}

/** One table's rows and structure, which arrive in the same response. */
function TablePane({
    name,
    view,
    expand,
    refreshKey,
    onQuery,
    onJump,
}: {
    name: string;
    view: View;
    expand: ReactNode;
    refreshKey: number;
    onQuery: (sql: string) => void;
    onJump: (name: string) => void;
}) {
    const [data, setData] = useState<TableData | null>(null);
    const [loading, setLoading] = useState(true);
    const [error, setError] = useState<string | null>(null);
    const [page, setPage] = useState(1);
    const [perPage, setPerPage] = useState(50);
    const [sort, setSort] = useState<Sort | null>(null);
    const [searchInput, setSearchInput] = useState('');
    const [search, setSearch] = useState('');

    useEffect(() => {
        const timer = window.setTimeout(() => {
            setSearch(searchInput.trim());
            setPage(1);
        }, 250);
        return () => window.clearTimeout(timer);
    }, [searchInput]);

    useEffect(() => {
        const controller = new AbortController();
        const params = new URLSearchParams({ page: String(page), per_page: String(perPage) });
        if (sort) {
            params.set('sort', sort.column);
            params.set('dir', sort.dir);
        }
        if (search) params.set('search', search);

        setLoading(true);
        api<TableData>(`/dev/db/tables/${encodeURIComponent(name)}?${params}`, { signal: controller.signal })
            .then((next) => {
                if (controller.signal.aborted) return;
                setData(next);
                setError(null);
                // Rows may have gone since the last look, leaving this page past the end.
                setPage((current) => Math.min(current, Math.max(1, Math.ceil(next.total / next.perPage))));
            })
            .catch((failure: unknown) => {
                if (!controller.signal.aborted) setError(failureText(failure));
            })
            .finally(() => {
                if (!controller.signal.aborted) setLoading(false);
            });
        return () => controller.abort();
    }, [name, page, perPage, sort, search, refreshKey]);

    const toggleSort = (column: string) => {
        setPage(1);
        setSort((current) => {
            if (current?.column !== column) return { column, dir: 'asc' };
            return current.dir === 'asc' ? { column, dir: 'desc' } : null;
        });
    };

    const structure = view === 'structure';
    return (
        <div className={view === 'query' ? 'hidden' : 'flex min-h-0 flex-1 flex-col'}>
            <Toolbar
                expand={expand}
                actions={
                    <ToolButton
                        label="Query this table"
                        onClick={() => onQuery(`SELECT * FROM "${name.replaceAll('"', '""')}" LIMIT 100;`)}
                    >
                        <SquareTerminal />
                    </ToolButton>
                }
            >
                <span className="min-w-0 flex-1 truncate font-mono font-medium text-foreground sm:flex-none">
                    {name}
                </span>
                {data && !structure && <span className="max-sm:hidden">{rowCount(data.total)}</span>}
                {loading && data && <Loader2 aria-label="Loading" className="size-3.5 animate-spin" />}
            </Toolbar>
            {!structure && (
                <div className={cn('shrink-0', reveal)}>
                    <SearchRow
                        value={searchInput}
                        onChange={setSearchInput}
                        placeholder="Search all columns…"
                        label="Search rows"
                    />
                </div>
            )}
            {error ? (
                <ErrorBanner message={error} />
            ) : !data ? (
                <Loading label="Loading table…" />
            ) : (
                <>
                    {/* Hidden rather than unmounted, so the scroll and open cell survive a look at the structure. */}
                    <div
                        className={
                            structure ? 'hidden' : cn('flex min-h-0 flex-1 flex-col', reveal, loading && 'opacity-60')
                        }
                    >
                        {data.rows.length === 0 ? (
                            <TableEmpty
                                className={cn('min-h-0 flex-1 py-8', flush)}
                                icon={<Table2 className="size-6" />}
                                title={search ? 'No matching rows' : 'This table is empty'}
                                hint={search ? `Nothing in ${name} contains “${search}”.` : undefined}
                            />
                        ) : (
                            <RowsTable
                                storageKey={`devdb:${name}`}
                                columns={data.columns.map((column) => ({
                                    name: column.name,
                                    type: column.type,
                                    pk: column.pk > 0,
                                }))}
                                rows={data.rows}
                                offset={(data.page - 1) * data.perPage}
                                sort={sort}
                                onSort={toggleSort}
                                footer={
                                    <TableFooter
                                        page={data.page}
                                        pageSize={data.perPage}
                                        total={data.total}
                                        totalPages={Math.max(1, Math.ceil(data.total / data.perPage))}
                                        onPageChange={setPage}
                                        onPageSizeChange={(size) => {
                                            setPerPage(size);
                                            setPage(1);
                                        }}
                                        itemLabel={data.total === 1 ? 'row' : 'rows'}
                                    />
                                }
                            />
                        )}
                    </div>
                    {structure && <StructureView data={data} onJump={onJump} />}
                </>
            )}
        </div>
    );
}

function ResizeHandle({
    pane,
    editor,
    onResize,
}: {
    pane: RefObject<HTMLDivElement | null>;
    editor: RefObject<HTMLDivElement | null>;
    onResize: (height: number) => void;
}) {
    const origin = useRef({ y: 0, height: 0 });
    // The rendered height, which the stylesheet may hold below the chosen one.
    const rendered = () => editor.current?.offsetHeight ?? EDITOR_MIN_HEIGHT;
    const resize = (height: number) => {
        const max = (pane.current?.clientHeight ?? Infinity) - RESERVED_HEIGHT;
        onResize(Math.round(Math.max(EDITOR_MIN_HEIGHT, Math.min(height, max))));
    };
    const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
        if (event.button !== 0) return;
        event.preventDefault();
        event.currentTarget.setPointerCapture(event.pointerId);
        origin.current = { y: event.clientY, height: rendered() };
    };
    const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
        if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
        resize(origin.current.height + event.clientY - origin.current.y);
    };
    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
        event.preventDefault();
        resize(rendered() + (event.key === 'ArrowUp' ? -22 : 22));
    };

    return (
        <div
            role="separator"
            aria-orientation="horizontal"
            aria-label="Resize editor"
            tabIndex={0}
            title="Drag to resize, double-click to reset"
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onDoubleClick={() => onResize(EDITOR_HEIGHT)}
            onKeyDown={onKeyDown}
            className="group flex h-2 shrink-0 cursor-row-resize touch-none items-center justify-center border-y border-border/60 bg-muted/30 outline-none select-none hover:bg-muted focus-visible:bg-muted"
        >
            <span className="h-0.5 w-8 rounded-full bg-foreground/15 transition-colors group-hover:bg-foreground/40 group-focus-visible:bg-ring" />
        </div>
    );
}

function QueryResults({ result, running }: { result: QueryResult | null; running: boolean }) {
    const pagination = usePagination(result?.rows ?? [], 'devdb-results', 50);
    if (!result) {
        return running ? (
            <Loading label="Running query…" />
        ) : (
            <TableEmpty
                className={cn('min-h-0 flex-1 py-8', flush)}
                icon={<Table2 className="size-6" />}
                title="No results yet"
                hint="Write a query and run it."
            />
        );
    }
    if (result.kind === 'error') return <ErrorBanner message={result.error ?? 'The query failed.'} />;
    return (
        <div className={cn('flex min-h-0 flex-1 flex-col', running && 'opacity-60')}>
            <div className="flex min-h-9 shrink-0 flex-wrap items-center gap-x-3 gap-y-1 border-b border-border/60 px-3 py-1 text-xs text-muted-foreground tabular-nums">
                <span>
                    {result.kind === 'rows'
                        ? rowCount(result.rows.length)
                        : `${rowCount(result.affected ?? 0)} affected`}
                </span>
                <span>{result.elapsedMs.toFixed(1)} ms</span>
                {result.truncated && (
                    <span className="rounded bg-amber-500/15 px-1.5 py-px font-medium text-amber-700 dark:text-amber-300">
                        Truncated
                    </span>
                )}
            </div>
            {result.rows.length > 0 ? (
                <RowsTable
                    columns={result.columns.map((name) => ({ name }))}
                    rows={pagination.paged}
                    offset={pagination.startIndex}
                    footer={<PaginationFooter pagination={pagination} noun="row" />}
                />
            ) : (
                <TableEmpty
                    className={cn('min-h-0 flex-1 py-8', flush)}
                    title={result.kind === 'rows' ? 'Query returned no rows' : 'Statement completed'}
                />
            )}
        </div>
    );
}

function storedHistory(): string[] {
    try {
        return JSON.parse(localStorage.getItem(HISTORY_KEY) ?? '[]') as string[];
    } catch {
        return [];
    }
}

/** One completion source for the editor's lifetime, fed with whatever is loaded now. */
function useCompletions(tables: TableSummary[], resultColumns: string[]) {
    const latest = useRef({ tables, resultColumns });
    const [{ cache, source }] = useState(() => {
        const cache = createColumnCache();
        const snapshot = (): StudioCatalog => ({
            engine: 'libsql',
            database: null,
            items: latest.current.tables.map(({ name, kind }) => ({ name, type: kind })),
            resultColumns: latest.current.resultColumns,
            read: async (query) => {
                const result = await runSql(query);
                if (result.kind === 'error') throw new Error(result.error);
                return result.rows;
            },
        });
        return { cache, source: studioCompletionSource(snapshot, cache) };
    });
    useEffect(() => {
        latest.current = { tables, resultColumns };
    });
    // Reloaded tables may have different columns.
    useEffect(() => {
        cache.clear();
    }, [cache, tables]);
    return source;
}

const NO_COLUMNS: string[] = [];

function QueryPane({
    active,
    expand,
    pane,
    tables,
    sql,
    onSql,
    onWrite,
}: {
    active: boolean;
    expand: ReactNode;
    pane: RefObject<HTMLDivElement | null>;
    tables: TableSummary[];
    sql: string;
    onSql: (sql: string) => void;
    onWrite: () => void;
}) {
    const [running, setRunning] = useState(false);
    const [result, setResult] = useState<QueryResult | null>(null);
    const [run, setRun] = useState(0);
    const [history, setHistory] = useState(storedHistory);
    const [height, setHeight] = useState(() => Number(localStorage.getItem(EDITOR_HEIGHT_KEY)) || EDITOR_HEIGHT);
    const editor = useRef<HTMLDivElement>(null);
    const completions = useCompletions(tables, result?.columns ?? NO_COLUMNS);

    useEffect(() => {
        localStorage.setItem(EDITOR_HEIGHT_KEY, String(height));
    }, [height]);

    const execute = async () => {
        const statement = sql.trim();
        if (!statement || running) return;
        setRunning(true);
        try {
            const next = await runSql(statement);
            setResult(next);
            setRun((count) => count + 1);
            if (next.kind !== 'error') {
                const updated = [statement, ...history.filter((entry) => entry !== statement)].slice(0, 20);
                localStorage.setItem(HISTORY_KEY, JSON.stringify(updated));
                setHistory(updated);
            }
            if (next.kind === 'statement') onWrite();
        } catch (failure) {
            setResult({ kind: 'error', columns: [], rows: [], error: failureText(failure), elapsedMs: 0 });
        } finally {
            setRunning(false);
        }
    };

    // Captured before CodeMirror, which would otherwise insert a blank line.
    const runShortcut = (event: KeyboardEvent) => {
        if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey)) return;
        event.preventDefault();
        event.stopPropagation();
        const view = event.target instanceof HTMLElement ? EditorView.findFromDOM(event.target) : null;
        if (view) closeCompletion(view);
        void execute();
    };

    return (
        <div className={active ? 'flex min-h-0 flex-1 flex-col' : 'hidden'}>
            <div onKeyDownCapture={runShortcut} className="contents">
                <Toolbar
                    expand={expand}
                    actions={
                        <>
                            <DropdownMenu>
                                <DropdownMenuTrigger
                                    render={
                                        <ToolButton label="Query history" disabled={history.length === 0}>
                                            <History />
                                        </ToolButton>
                                    }
                                />
                                <DropdownMenuContent
                                    align="end"
                                    className="max-h-72 w-[min(26rem,calc(100vw-2rem))] overflow-y-auto"
                                >
                                    {history.map((entry) => (
                                        <DropdownMenuItem key={entry} title={entry} onClick={() => onSql(entry)}>
                                            <span className="truncate font-mono text-xs">
                                                {entry.replace(/\s+/g, ' ')}
                                            </span>
                                        </DropdownMenuItem>
                                    ))}
                                </DropdownMenuContent>
                            </DropdownMenu>
                            <Button
                                size="sm"
                                className="order-last h-7"
                                title="Run (Ctrl/⌘ + Enter)"
                                disabled={running || !sql.trim()}
                                onClick={() => void execute()}
                            >
                                {running ? <Loader2 className="animate-spin" /> : <Play />}
                                Run
                                <kbd className="font-sans text-[10px] font-normal opacity-60 max-sm:hidden">
                                    Ctrl/⌘ ↵
                                </kbd>
                            </Button>
                        </>
                    }
                />
                <div
                    ref={editor}
                    style={{ height }}
                    className={cn(
                        'relative max-h-[calc(100%-13rem)] shrink-0',
                        'after:pointer-events-none after:absolute after:inset-y-0 after:left-0 after:w-0.5 focus-within:after:bg-ring/60',
                        editorChrome,
                        reveal,
                    )}
                >
                    <YamlCodeEditor
                        value={sql}
                        onChange={onSql}
                        language="sql"
                        placeholder="SELECT * FROM table_name LIMIT 50;"
                        wrap
                        completions={completions}
                        className="min-h-0"
                    />
                </div>
            </div>
            <ResizeHandle pane={pane} editor={editor} onResize={setHeight} />
            <div className={cn('flex min-h-0 flex-1 flex-col', reveal)}>
                <QueryResults key={run} result={result} running={running} />
            </div>
        </div>
    );
}

export default function DevDb({
    tables,
    sizeBytes,
    sqliteVersion,
}: {
    tables: TableSummary[];
    sizeBytes: number;
    sqliteVersion: string;
}) {
    const [picked, setPicked] = useState(() => decodeURIComponent(window.location.hash.slice(1)));
    // A dropped or unknown table falls back to the first one.
    const selected = (tables.find((table) => table.name === picked) ?? tables[0])?.name ?? null;
    const [view, setView] = useState<View>('data');
    const [sql, setSql] = useState(() => localStorage.getItem(DRAFT_KEY) ?? DEFAULT_SQL);
    const [refreshKey, setRefreshKey] = useState(0);
    const [refreshing, setRefreshing] = useState(false);
    const [expanded, setExpanded] = useState(false);
    const pane = useRef<HTMLDivElement>(null);

    useEffect(() => {
        localStorage.setItem(DRAFT_KEY, sql);
    }, [sql]);

    useEffect(() => {
        if (!expanded) return;
        const onKey = (event: globalThis.KeyboardEvent) => {
            // An open cell inspector takes Escape first.
            if (event.key === 'Escape' && !document.querySelector('[data-slot="sheet-content"]')) setExpanded(false);
        };
        window.addEventListener('keydown', onKey, true);
        return () => window.removeEventListener('keydown', onKey, true);
    }, [expanded]);

    const refresh = () => {
        setRefreshKey((key) => key + 1);
        router.reload({
            only: ['tables', 'sizeBytes'],
            onStart: () => setRefreshing(true),
            onFinish: () => setRefreshing(false),
        });
    };

    const open = (name: string, next: View) => {
        setPicked(name);
        setView(next);
        window.history.replaceState(window.history.state, '', `#${encodeURIComponent(name)}`);
    };

    const expand = (
        <ToolButton label={expanded ? 'Restore (Esc)' : 'Expand'} onClick={() => setExpanded(!expanded)}>
            {expanded ? <Minimize2 /> : <Maximize2 />}
        </ToolButton>
    );

    return (
        <>
            <Head title="SQLite Studio" />
            <div className="flex min-h-fit w-full flex-1 flex-col gap-5 lg:min-h-0">
                <SectionHeader
                    title="SQLite Studio"
                    description={`${tables.length} tables · ${formatBytes(sizeBytes)} · SQLite ${sqliteVersion} · Dev only`}
                />
                <div className="flex flex-1 flex-col overflow-hidden rounded-xl border border-border/70 bg-card lg:min-h-0 lg:flex-row">
                    <Explorer
                        tables={tables}
                        selected={selected}
                        refreshing={refreshing}
                        onRefresh={refresh}
                        onPick={(name) => open(name, view === 'query' ? 'data' : view)}
                        onInspect={(name) => open(name, 'structure')}
                    />
                    <div
                        ref={pane}
                        className={cn(
                            'flex min-w-0 flex-col',
                            expanded
                                ? 'fixed inset-2 z-40 overflow-hidden rounded-xl border border-border bg-card shadow-2xl sm:inset-6'
                                : 'relative h-[36rem] shrink-0 lg:h-auto lg:min-h-0 lg:flex-1 lg:shrink',
                        )}
                    >
                        <ViewTabs view={view} onView={setView} />
                        {selected ? (
                            <TablePane
                                key={selected}
                                name={selected}
                                view={view}
                                expand={expand}
                                refreshKey={refreshKey}
                                onQuery={(next) => {
                                    setSql(next);
                                    setView('query');
                                }}
                                onJump={(name) => open(name, 'structure')}
                            />
                        ) : (
                            view !== 'query' && (
                                <>
                                    <Toolbar expand={expand} />
                                    <TableEmpty
                                        className={cn('min-h-0 flex-1 py-8', flush)}
                                        icon={<Table2 className="size-6" />}
                                        title="No tables yet"
                                    />
                                </>
                            )
                        )}
                        <QueryPane
                            active={view === 'query'}
                            expand={expand}
                            pane={pane}
                            tables={tables}
                            sql={sql}
                            onSql={setSql}
                            onWrite={refresh}
                        />
                    </div>
                </div>
            </div>
        </>
    );
}
