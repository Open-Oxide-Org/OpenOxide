/**
 * The Data view's grid: sortable headers, a selected cell that the keyboard moves, and staged editing
 * where rows can be told apart.
 */
import { Maximize2, Trash2, Undo2 } from 'lucide-react';
import { type KeyboardEvent, type ReactNode, useRef, useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { cn } from '../../../lib/utils';
import { Checkbox } from '../../ui/checkbox';
import { DataTable, PaginationFooter, TableEmpty, Td, Th, Tr, usePagination } from '../../ui/table';
import { BooleanEditor, type Draft, InlineEditor, LargeEditor, type Move } from './CellEditor';
import { CellSheet, CellValue, type InspectedCell, jsonText, plainText } from './cells';
import { NO_CHANGES } from './changes';
import { download, toCsv, toJson } from './export';
import { SelectionBar } from './SelectionBar';
import type { RowChange, Sort, TableChanges, TableMeta } from './sql';

export interface GridEditing {
    meta: TableMeta;
    changes: TableChanges;
    stage: (update: (current: TableChanges) => TableChanges) => void;
    /** Staged changes stay marked while saving or locked, but cannot be touched. */
    frozen: boolean;
    /** MySQL and libSQL keep booleans as 1 and 0. */
    numericBooleans: boolean;
}

/** Longer values may have been cut short on the way here, and saving one back would lose the rest. */
const LONGEST_EDITABLE = 60_000;
/** Longer values, and any with line breaks, are edited in the panel rather than inside the cell. */
const LONGEST_INLINE = 120;
const BOOLEAN = /^(bool|boolean|tinyint\(1\))$/i;

const rowButton =
    'grid size-5 shrink-0 cursor-pointer place-items-center rounded text-muted-foreground outline-none hover:bg-foreground/10 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50';
const onHover = 'opacity-0 group-hover/row:opacity-100 group-focus-within/row:opacity-100 pointer-coarse:opacity-100';
/** The cell draws its own box, so it needs the whole of the table cell. */
const bare = 'p-0! items-stretch!';
const dirtyCorner =
    'after:pointer-events-none after:absolute after:top-0 after:right-0 after:border-4 after:border-transparent after:border-t-warning-solid after:border-r-warning-solid';
const NONE: ReadonlySet<number> = new Set();
const tones = {
    new: 'bg-success-bg shadow-[inset_3px_0_0_var(--success-solid)]',
    deleted: 'bg-danger-bg shadow-[inset_3px_0_0_var(--danger-solid)]',
    edited: 'shadow-[inset_3px_0_0_var(--warning-solid)]',
};

const editedText = (value: unknown) => (value === null || value === undefined ? null : plainText(value));

interface Position {
    line: string;
    column: number;
}

/** A row on screen: one of the new ones, or one read from the table. */
interface Line {
    id: string;
    row?: unknown[];
    insert?: TableChanges['inserts'][number];
    number: number;
    /** The row's identity, `null` when it cannot be changed. */
    key: string | null;
}

export function DataGrid({
    name,
    columns,
    rows,
    sql,
    sort,
    onSort,
    editing,
    insert,
}: {
    /** The table's, for the names of downloads. */
    name: string;
    columns: string[];
    rows: unknown[][];
    sql: boolean;
    sort: Sort | null;
    onSort?: (column: string) => void;
    /** `null` while the table is read-only or has no way to tell its rows apart. */
    editing: GridEditing | null;
    insert?: (columns: string[], values: unknown[]) => string;
}) {
    const pagination = usePagination(rows, 'studio-results', 50);
    const [cell, setCell] = useState<InspectedCell | null>(null);
    const [selected, setSelected] = useState<Position | null>(null);
    const [open, setOpen] = useState<(Position & { large?: boolean; typed?: string; draft?: Draft }) | null>(null);
    const grid = useRef<HTMLDivElement>(null);
    const offset = (pagination.page - 1) * pagination.pageSize;
    /** Row numbers with their box ticked. They belong to one page, so leaving it drops them. */
    const page = `${pagination.page}/${pagination.pageSize}`;
    const [ticks, setTicks] = useState({ page, rows: NONE });
    if (ticks.page !== page) setTicks({ page, rows: NONE });
    const ticked = ticks.page === page ? ticks.rows : NONE;
    const setTicked = (next: ReadonlySet<number>) => setTicks({ page, rows: next });
    /** Where a Shift+click range starts, and whether Shift was held for the click in progress. */
    const anchor = useRef<number | null>(null);
    const shift = useRef(false);
    const changes = editing?.changes ?? NO_CHANGES;
    const frozen = editing?.frozen ?? true;

    const meta = new Map(editing?.meta.columns.map((column) => [column.name, column]));
    const identity = editing?.meta.identity.map((name) => [name, columns.indexOf(name)] as const) ?? [];
    /** A row can be changed only when every identity value is present, whole and not NULL. */
    const rowKey = (row: unknown[]) => {
        const values = identity.map(([, index]) => row[index]);
        const whole = values.every(
            (value) => value !== null && value !== undefined && plainText(value).length < LONGEST_EDITABLE,
        );
        return editing && identity.length && whole ? JSON.stringify(values) : null;
    };

    const lines: Line[] = [
        ...changes.inserts.map((entry) => ({ id: `new-${entry.id}`, insert: entry, number: -1, key: null })),
        ...pagination.paged.map((row, index) => ({
            id: String(offset + index),
            row,
            number: offset + index,
            key: rowKey(row),
        })),
    ];

    const pageLines = lines.filter((line) => line.row !== undefined);
    const checked = pageLines.filter((line) => ticked.has(line.number));
    const allChecked = pageLines.length > 0 && checked.length === pageLines.length;

    const tick = (number: number, on: boolean) => {
        const next = new Set(ticked);
        const from = shift.current && anchor.current !== null ? anchor.current : number;
        for (let row = Math.min(from, number); row <= Math.max(from, number); row++) {
            if (on) next.add(row);
            else next.delete(row);
        }
        anchor.current = number;
        setTicked(next);
    };

    // The rows as read from the database, like the toolbar's export; staged edits are not in them.
    const checkedRows = () => checked.map((line) => line.row as unknown[]);
    const copy = async (text: string, what: string) => {
        if (await copyText(text)) toast.success(`Copied ${checked.length} ${what}`);
    };

    const describe = (line: Line, column: number) => {
        const name = columns[column];
        const staged = line.key === null ? undefined : changes.rows[line.key];
        const original = line.row?.[column];
        const modified = staged !== undefined && name in staged.values;
        const value = line.insert ? line.insert.values[name] : modified ? staged.values[name] : original;
        const tooLong = original != null && plainText(original).length >= LONGEST_EDITABLE;
        const reason = !editing ? null : (meta.get(name)?.locked ?? (tooLong ? 'Too long to edit here' : null));
        const editable =
            !frozen && !reason && (line.insert !== undefined || (line.key !== null && staged?.deleted !== true));
        return { name, staged, original, modified, value, reason, editable };
    };

    const focusCell = ({ line, column }: Position) =>
        requestAnimationFrame(() =>
            grid.current?.querySelector<HTMLElement>(`[data-cell="${line}:${column}"]`)?.focus(),
        );

    const select = (position: Position) => {
        setSelected(position);
        focusCell(position);
    };

    /** The cell reached from `from`; Tab runs on into the next row, and `null` means it leaves the grid. */
    const neighbour = (from: Position, rowStep: number, columnStep: number, wrap = false): Position | null => {
        let line = lines.findIndex(({ id }) => id === from.line) + rowStep;
        let column = from.column + columnStep;
        if (wrap && column >= columns.length) [line, column] = [line + 1, 0];
        if (wrap && column < 0) [line, column] = [line - 1, columns.length - 1];
        const target = lines[line];
        return target && column >= 0 && column < columns.length ? { line: target.id, column } : null;
    };

    const inspect = (line: Line, column: number) => {
        // What the grid shows, staged edits included.
        const values = columns.map((_, index) => describe(line, index).value ?? null);
        setCell({ columns, values, index: column, row: Math.max(line.number, 0), line: line.id });
    };

    /** Lets the value panel edit the cell it was opened from, under the same rules as the grid. */
    const inspectedEdit = () => {
        const line = lines.find(({ id }) => id === cell?.line);
        if (!cell || !line) return undefined;
        const { editable, name, value } = describe(line, cell.index);
        if (!editable) return undefined;
        const column = meta.get(name);
        return {
            initial: (line.insert ? value : editedText(value)) as Draft,
            type: column?.type ?? '',
            nullable: column?.nullable ?? false,
            onApply: (next: Draft) => {
                if (next !== undefined) stageValue(line, cell.index, next);
                setCell(null);
                select({ line: line.id, column: cell.index });
            },
        };
    };

    /** Edits the cell where that is possible, and shows its value where it is not. */
    const activate = (line: Line, column: number, typed?: string) => {
        const { editable, value, name } = describe(line, column);
        if (!editable) {
            if (typed === undefined && line.row) inspect(line, column);
            return;
        }
        const text = value == null ? '' : plainText(value);
        const large =
            text.includes('\n') ||
            text.length > LONGEST_INLINE ||
            /^json/i.test(meta.get(name)?.type ?? '') ||
            jsonText(value) !== null;
        setOpen({ line: line.id, column, large, typed: large ? undefined : typed });
    };

    const stageValue = (line: Line, column: number, next: string | null) => {
        const { name, original } = describe(line, column);
        editing?.stage((current) => {
            if (line.insert) {
                const { id } = line.insert;
                return {
                    ...current,
                    inserts: current.inserts.map((entry) =>
                        entry.id === id ? { ...entry, values: { ...entry.values, [name]: next } } : entry,
                    ),
                };
            }
            if (line.key === null) return current;
            return changeRow(current, line, (row) => {
                const values = { ...row.values, [name]: next };
                // The value first edited from, however often it changes.
                const originals = {
                    ...row.original,
                    [name]: name in row.original ? row.original[name] : original,
                };
                // Editors turn CRLF into LF, which alone is not an edit.
                if (next === (editedText(original)?.replaceAll('\r\n', '\n') ?? null)) {
                    delete values[name];
                    delete originals[name];
                }
                return { ...row, values, original: originals };
            });
        });
    };

    const changeRow = (current: TableChanges, line: Line, update: (row: RowChange) => RowChange): TableChanges => {
        const key = line.key as string;
        const where = Object.fromEntries(identity.map(([name, index]) => [name, line.row?.[index]]));
        const next = update(current.rows[key] ?? { where, values: {}, original: {}, deleted: false });
        const others = { ...current.rows };
        if (next.deleted || Object.keys(next.values).length) others[key] = next;
        else delete others[key];
        return { ...current, rows: others };
    };

    const deletable = editing && !frozen ? checked.filter((line) => line.key !== null) : [];
    const deleteChecked = () => {
        editing?.stage((current) =>
            deletable.reduce((next, line) => changeRow(next, line, (row) => ({ ...row, deleted: true })), current),
        );
        setTicked(NONE);
    };

    const commit = (line: Line, column: number, value: Draft, move: Move) => {
        if (value !== undefined) stageValue(line, column, value);
        setOpen(null);
        if (move === 'blur') return;
        const from = { line: line.id, column };
        const to =
            move === 'down'
                ? neighbour(from, 1, 0)
                : move === 'left'
                  ? neighbour(from, 0, -1, true)
                  : move === 'right'
                    ? neighbour(from, 0, 1, true)
                    : null;
        select(to ?? from);
    };

    const onCellKey = (event: KeyboardEvent<HTMLDivElement>, line: Line, column: number) => {
        if (event.target !== event.currentTarget) return;
        const from = { line: line.id, column };
        const moves: Record<string, () => Position | null> = {
            ArrowUp: () => neighbour(from, -1, 0),
            ArrowDown: () => neighbour(from, 1, 0),
            ArrowLeft: () => neighbour(from, 0, -1),
            ArrowRight: () => neighbour(from, 0, 1),
            Home: () => ({ line: line.id, column: 0 }),
            End: () => ({ line: line.id, column: columns.length - 1 }),
            Tab: () => neighbour(from, 0, event.shiftKey ? -1 : 1, true),
        };
        const command = event.ctrlKey || event.metaKey;
        if (command && event.key.toLowerCase() === 'c') {
            const { value } = describe(line, column);
            void copyText(value == null ? 'NULL' : plainText(value)).then((ok) => ok && toast.success('Copied'));
        } else if (command || event.altKey) {
            return;
        } else if (moves[event.key]) {
            const to = moves[event.key]();
            // Past the last cell, Tab goes on to whatever follows the grid.
            if (to) select(to);
            else if (event.key === 'Tab') return;
        } else if (event.key === 'Enter' || event.key === 'F2') {
            activate(line, column);
        } else if (event.key === ' ' && line.row) {
            inspect(line, column);
        } else if (event.key.length === 1 && event.key !== ' ' && describe(line, column).editable) {
            activate(line, column, event.key);
        } else {
            return;
        }
        event.preventDefault();
    };

    // One cell is in the tab order: the selected one, or the first while it is not on screen.
    const reachable = lines.some(({ id }) => id === selected?.line) ? selected : { line: lines[0]?.id, column: 0 };

    const renderCell = (line: Line, column: number): ReactNode => {
        const { name, value, modified, reason, editable, staged } = describe(line, column);
        const current = selected?.line === line.id && selected.column === column;
        const editor = open && open.line === line.id && open.column === column && editable ? open : null;
        const { type = '', nullable = false } = meta.get(name) ?? {};
        const shared = {
            label: name,
            initial: (editor?.draft !== undefined ? editor.draft : line.insert ? value : editedText(value)) as Draft,
            onCommit: (next: Draft, move: Move) => commit(line, column, next, move),
            onCancel: () => {
                setOpen(null);
                select({ line: line.id, column });
            },
        };

        return (
            <div
                data-cell={`${line.id}:${column}`}
                tabIndex={reachable?.line === line.id && reachable.column === column ? 0 : -1}
                aria-selected={current}
                aria-label={`${name}: ${value === undefined ? 'DEFAULT' : value === null ? 'NULL' : plainText(value).slice(0, 80)}`}
                title={reason ?? undefined}
                onFocus={() => setSelected({ line: line.id, column })}
                onClick={() => {
                    // A second tap stands in for the double-click that touch screens lack.
                    if (current && !editor && window.matchMedia('(pointer: coarse)').matches) activate(line, column);
                }}
                onDoubleClick={() => !editor && activate(line, column)}
                onKeyDown={(event) => onCellKey(event, line, column)}
                className={cn(
                    'group/cell relative flex min-h-9 w-full cursor-default items-center gap-1 px-3 outline-none select-none',
                    current && 'bg-primary/5 ring-2 ring-primary ring-inset',
                    modified && !staged?.deleted && dirtyCorner,
                )}
            >
                <span className="min-w-0 flex-1 truncate">
                    {value === undefined ? (
                        <span className="text-muted-foreground/60 italic">DEFAULT</span>
                    ) : (
                        <CellValue value={value} />
                    )}
                </span>
                {line.row && !editor && (
                    <button
                        type="button"
                        tabIndex={-1}
                        className={cn(rowButton, 'hidden group-hover/cell:grid', current && 'grid')}
                        title="View value (Space)"
                        aria-label="View value"
                        onClick={() => inspect(line, column)}
                        onDoubleClick={(event) => event.stopPropagation()}
                    >
                        <Maximize2 className="size-3" />
                    </button>
                )}
                {editor &&
                    (editor.large ? (
                        <LargeEditor {...shared} type={type} nullable={nullable} />
                    ) : BOOLEAN.test(type) ? (
                        <BooleanEditor
                            {...shared}
                            numeric={editing?.numericBooleans ?? false}
                            nullable={nullable}
                            typed={editor.typed}
                        />
                    ) : (
                        <InlineEditor
                            {...shared}
                            typed={editor.typed}
                            nullable={nullable}
                            onExpand={(draft) => setOpen({ ...editor, large: true, draft })}
                        />
                    ))}
            </div>
        );
    };

    return (
        <div ref={grid} className="flex min-h-0 flex-1 flex-col">
            <DataTable
                className="rounded-none border-0 bg-transparent"
                head={
                    <>
                        <Th
                            width={48}
                            className="px-0! [&>[role=separator]]:hidden [&>span]:justify-center [&>span]:overflow-visible"
                        >
                            <Checkbox
                                aria-label="Select all rows on this page"
                                checked={allChecked}
                                indeterminate={checked.length > 0 && !allChecked}
                                disabled={pageLines.length === 0}
                                onCheckedChange={() => {
                                    anchor.current = null;
                                    setTicked(allChecked ? NONE : new Set(pageLines.map((line) => line.number)));
                                }}
                            />
                        </Th>
                        <Th width={80} icon={<></>}>
                            <span>#</span>
                        </Th>
                        {columns.map((column, index) => (
                            <Th
                                key={index}
                                width={200}
                                icon={<></>}
                                sorted={sort?.column === column ? sort.direction : undefined}
                                onSort={onSort && (() => onSort(column))}
                            >
                                <span className="font-mono">{column}</span>
                            </Th>
                        ))}
                    </>
                }
                footer={<PaginationFooter pagination={pagination} noun="row" />}
            >
                {lines.map((line) => {
                    const staged = line.key === null ? undefined : changes.rows[line.key];
                    const deleted = staged?.deleted === true;
                    const tone = line.insert ? 'new' : deleted ? 'deleted' : staged ? 'edited' : null;
                    return (
                        <Tr key={line.id} selected={line.row !== undefined && ticked.has(line.number)}>
                            <Td height={36} className={cn('justify-center px-0!', tone && tones[tone])}>
                                {line.row && (
                                    <span
                                        className="flex select-none"
                                        onClickCapture={(event) => (shift.current = event.shiftKey)}
                                        // Shift+click would otherwise drag a text selection across the rows.
                                        onMouseDown={(event) => event.shiftKey && event.preventDefault()}
                                    >
                                        <Checkbox
                                            aria-label={`Select row ${line.number + 1}`}
                                            checked={ticked.has(line.number)}
                                            onCheckedChange={(on) => tick(line.number, on)}
                                        />
                                    </span>
                                )}
                            </Td>
                            <Td
                                muted
                                mono
                                height={36}
                                className={cn(line.insert && 'bg-success-bg', deleted && 'bg-danger-bg')}
                            >
                                {line.insert ? (
                                    <>
                                        <span className="min-w-6 text-[10px] font-semibold text-success">NEW</span>
                                        <button
                                            type="button"
                                            disabled={frozen}
                                            className={rowButton}
                                            title="Remove new row"
                                            aria-label="Remove new row"
                                            onClick={() => {
                                                const { id } = line.insert as { id: number };
                                                editing?.stage((current) => ({
                                                    ...current,
                                                    inserts: current.inserts.filter((entry) => entry.id !== id),
                                                }));
                                            }}
                                        >
                                            <Trash2 className="size-3" />
                                        </button>
                                    </>
                                ) : (
                                    <>
                                        <span className="min-w-6">{line.number + 1}</span>
                                        {line.key !== null && !frozen && (
                                            <button
                                                type="button"
                                                className={cn(rowButton, deleted ? 'text-danger' : onHover)}
                                                title={deleted ? 'Keep row' : 'Delete row'}
                                                aria-label={`${deleted ? 'Keep' : 'Delete'} row ${line.number + 1}`}
                                                aria-pressed={deleted}
                                                onClick={() =>
                                                    editing?.stage((current) =>
                                                        changeRow(current, line, (row) => ({
                                                            ...row,
                                                            deleted: !row.deleted,
                                                        })),
                                                    )
                                                }
                                            >
                                                {deleted ? <Undo2 className="size-3" /> : <Trash2 className="size-3" />}
                                            </button>
                                        )}
                                    </>
                                )}
                            </Td>
                            {columns.map((name, column) => (
                                <Td
                                    key={column}
                                    mono
                                    height={36}
                                    className={cn(
                                        bare,
                                        line.insert && 'bg-success-bg',
                                        staged && name in staged.values && !deleted && 'bg-warning-bg',
                                        deleted && 'bg-danger-bg line-through decoration-danger',
                                    )}
                                >
                                    {renderCell(line, column)}
                                </Td>
                            ))}
                        </Tr>
                    );
                })}
            </DataTable>
            {lines.length === 0 && (
                <TableEmpty className="shrink-0 rounded-none border-0 bg-transparent py-6" title="No rows" />
            )}
            {checked.length > 0 && (
                <SelectionBar
                    count={checked.length}
                    onClear={() => setTicked(NONE)}
                    onCopyJson={() => void copy(toJson(columns, checkedRows()), 'rows as JSON')}
                    onCopyInsert={
                        insert &&
                        (() =>
                            void copy(
                                checkedRows()
                                    .map((row) => insert(columns, row))
                                    .join('\n'),
                                'INSERT statements',
                            ))
                    }
                    onExport={(format) => {
                        const file = `${name}-selected.${format}`;
                        if (format === 'csv') download(file, 'text/csv', toCsv(columns, checkedRows()));
                        else download(file, 'application/json', toJson(columns, checkedRows()));
                    }}
                    onDelete={deletable.length ? deleteChecked : undefined}
                />
            )}
            <CellSheet cell={cell} onClose={() => setCell(null)} sql={sql} insert={insert} edit={inspectedEdit()} />
        </div>
    );
}
