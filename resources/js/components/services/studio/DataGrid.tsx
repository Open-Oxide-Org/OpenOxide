/**
 * The Data view's grid: sortable headers, a selected cell that the keyboard moves, and staged editing
 * where rows can be told apart.
 */
import { Copy, CopyPlus, Eraser, ListFilter, ListX, Maximize2, Pencil, RotateCcw, Trash2, Undo2 } from 'lucide-react';
import { type ClipboardEvent, type KeyboardEvent, type MouseEvent, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { useStableCallback } from '../../../hooks/useStableCallback';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { Checkbox } from '../../ui/checkbox';
import { DataTable, PaginationFooter, TableEmpty, Th, usePagination } from '../../ui/table';
import type { Draft, Move } from './CellEditor';
import { type CellAction, CellMenu } from './CellMenu';
import { CellSheet, type InspectedCell, plainText } from './cells';
import { NO_CHANGES } from './changes';
import { download, toCsv, toJson } from './export';
import {
    type CellRules,
    describeCell,
    editedText,
    type GridApi,
    GridRow,
    isLarge,
    type Line,
    LONGEST_EDITABLE,
    type OpenCell,
} from './GridRow';
import { RowActions, type RowSelection, SelectionActions } from './RowActions';
import {
    draftRow,
    type Filter,
    filterFor,
    type RowChange,
    type Sort,
    type TableChanges,
    type TableColumn,
    type TableMeta,
} from './sql';
import { normalize, validate } from './validate';

export interface GridEditing {
    meta: TableMeta;
    changes: TableChanges;
    stage: (update: (current: TableChanges) => TableChanges) => void;
    /** Saving or loading: staged changes stay marked but cannot be touched. */
    frozen: boolean;
    /** MySQL and libSQL keep booleans as 1 and 0. */
    numericBooleans: boolean;
}

/** A cell to bring on screen; `at` makes asking twice count twice. */
export interface Jump {
    row: string;
    column: string | null;
    at: number;
}

const NONE: ReadonlySet<string> = new Set();
const NO_META: ReadonlyMap<string, TableColumn> = new Map();

interface Position {
    line: string;
    column: number;
}

export function DataGrid({
    name,
    columns,
    rows,
    view,
    sql,
    sort,
    onSort,
    editing,
    uneditable,
    insert,
    actionsSlot,
    failure,
    jump,
    onFilter,
    onFocusColumn,
}: {
    /** The table's, for the names of downloads. */
    name: string;
    columns: string[];
    rows: unknown[][];
    /** The filter and order behind the rows: a new one starts again from the first page. */
    view: string;
    sql: boolean;
    sort: Sort | null;
    onSort?: (column: string) => void;
    /** `null` while the table has no way to tell its rows apart. */
    editing: GridEditing | null;
    /** Why that is. */
    uneditable?: string | null;
    insert?: (columns: string[], values: unknown[]) => string;
    /** Where the toolbar takes the row actions; absent where there is no toolbar. */
    actionsSlot?: HTMLElement | null;
    failure?: { row: string | null; column: string | null; message: string } | null;
    jump?: Jump | null;
    onFilter?: (filter: Filter) => void;
    onFocusColumn?: (column: string) => void;
}) {
    const pagination = usePagination(rows, 'studio-results', 50);
    const [cell, setCell] = useState<InspectedCell | null>(null);
    const [selected, setSelected] = useState<Position | null>(null);
    const [open, setOpen] = useState<OpenCell | null>(null);
    const [menu, setMenu] = useState<(Position & { x: number; y: number }) | null>(null);
    const grid = useRef<HTMLDivElement>(null);
    const offset = (pagination.page - 1) * pagination.pageSize;
    /** Rows with their box ticked. They belong to one page, so leaving it drops them. */
    const page = `${pagination.page}/${pagination.pageSize}`;
    const [ticks, setTicks] = useState({ page, rows: NONE });
    if (ticks.page !== page) setTicks({ page, rows: NONE });
    const ticked = ticks.page === page ? ticks.rows : NONE;
    const setTicked = (next: ReadonlySet<string>) => setTicks({ page, rows: next });
    /** Where a Shift+click range starts. */
    const anchor = useRef<string | null>(null);

    // Ticks and the open editor point at row positions, which new rows do not keep.
    const [seen, setSeen] = useState({ rows, view });
    if (seen.rows !== rows || seen.view !== view) {
        setSeen({ rows, view });
        setOpen(null);
        setMenu(null);
        setTicked(NONE);
        if (seen.view !== view) pagination.setPage(1);
    }

    const changes = editing?.changes ?? NO_CHANGES;
    const frozen = editing ? editing.frozen : true;
    const meta = editing?.meta;
    const numeric = editing?.numericBooleans ?? false;
    const columnsMeta = useMemo(
        () => (meta ? new Map(meta.columns.map((column) => [column.name, column])) : NO_META),
        [meta],
    );
    const rules: CellRules = useMemo(
        () => ({ meta: columnsMeta, editing: meta !== undefined, frozen, numeric }),
        [columnsMeta, meta, frozen, numeric],
    );

    const identity = useMemo(
        () => meta?.identity.map((column) => [column, columns.indexOf(column)] as const) ?? [],
        [meta, columns],
    );
    /** A row can be changed only when every identity value is present, whole and not NULL. */
    const rowKey = useMemo(
        () => (row: unknown[]) => {
            const values = identity.map(([, index]) => row[index]);
            const whole = values.every(
                (value) => value !== null && value !== undefined && plainText(value).length < LONGEST_EDITABLE,
            );
            return identity.length && whole ? JSON.stringify(values) : null;
        },
        [identity],
    );
    const drafts: Line[] = useMemo(
        () => changes.inserts.map((entry) => ({ id: draftRow(entry.id), insert: entry, number: -1, key: null })),
        [changes.inserts],
    );
    const read: Line[] = useMemo(
        () =>
            pagination.paged.map((row, index) => ({
                id: String(offset + index),
                row,
                number: offset + index,
                key: rowKey(row),
            })),
        [pagination.paged, offset, rowKey],
    );
    const lines = useMemo(() => [...drafts, ...read], [drafts, read]);

    const stagedOf = (line: Line) => (line.key === null ? undefined : changes.rows[line.key]);
    const describe = (line: Line, column: number) => describeCell(line, columns[column], column, stagedOf(line), rules);
    const lineOf = (id: string) => lines.find((line) => line.id === id);

    const element = ({ line, column }: Position) =>
        grid.current?.querySelector<HTMLElement>(`[data-cell="${line}:${column}"]`);
    const focusCell = (position: Position) => requestAnimationFrame(() => element(position)?.focus());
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

    const inspect = useStableCallback((line: Line, column: number) => {
        // What the grid shows, staged edits included.
        const values = columns.map((_, index) => describe(line, index).value ?? null);
        setCell({ columns, values, index: column, row: Math.max(line.number, 0), line: line.id });
    });

    /** Edits the cell where that is possible, and shows its value where it is not. */
    const activate = useStableCallback((line: Line, column: number, typed?: string) => {
        const { editable, value, info } = describe(line, column);
        if (!editable) {
            if (typed === undefined && line.row) inspect(line, column);
            return;
        }
        const large = isLarge(info?.type ?? '', value);
        setSelected({ line: line.id, column });
        setOpen({ line: line.id, column, large, typed: large ? undefined : typed });
    });

    const changeRow = (current: TableChanges, line: Line, update: (row: RowChange) => RowChange): TableChanges => {
        const key = line.key as string;
        const where = Object.fromEntries(identity.map(([column, index]) => [column, line.row?.[index]]));
        const next = update(current.rows[key] ?? { where, values: {}, original: {}, deleted: false });
        const others = { ...current.rows };
        if (next.deleted || Object.keys(next.values).length) others[key] = next;
        else delete others[key];
        return { ...current, rows: others };
    };

    /** `undefined` takes the cell back to how it was. */
    const stageValue = (line: Line, column: number, next: string | null | undefined) => {
        const { name, original } = describe(line, column);
        editing?.stage((current) => {
            if (line.insert) {
                const { id } = line.insert;
                return {
                    ...current,
                    inserts: current.inserts.map((entry) => {
                        if (entry.id !== id) return entry;
                        const values = { ...entry.values };
                        if (next === undefined) delete values[name];
                        else values[name] = next;
                        return { ...entry, values };
                    }),
                };
            }
            if (line.key === null) return current;
            return changeRow(current, line, (row) => {
                const values = { ...row.values };
                const originals = { ...row.original };
                // Editors turn CRLF into LF, which alone is not an edit.
                if (next === undefined || next === (editedText(original)?.replaceAll('\r\n', '\n') ?? null)) {
                    delete values[name];
                    delete originals[name];
                } else {
                    values[name] = next;
                    // The value first edited from, however often it changes.
                    if (!(name in originals)) originals[name] = original;
                }
                return { ...row, values, original: originals };
            });
        });
    };

    const commit = useStableCallback((line: Line, column: number, value: Draft, move: Move) => {
        if (value !== undefined) stageValue(line, column, value);
        setOpen(null);
        if (move === 'blur') return;
        const from = { line: line.id, column };
        if (move === 'down') return select(neighbour(from, 1, 0) ?? from);
        if (move === 'stay') return select(from);
        // Tab carries on to the next cell that can be edited, and opens it.
        const step = move === 'left' ? -1 : 1;
        for (let to = neighbour(from, 0, step, true); to; to = neighbour(to, 0, step, true)) {
            const target = lineOf(to.line);
            if (!target) break;
            const next = describe(target, to.column);
            if (!next.editable) continue;
            if (isLarge(next.info?.type ?? '', next.value)) return select(to);
            setSelected(to);
            setOpen(to);
            return;
        }
        select(from);
    });

    const cancel = useStableCallback((line: Line, column: number) => {
        setOpen(null);
        select({ line: line.id, column });
    });
    const expand = useStableCallback((draft: Draft) =>
        setOpen((current) => current && { ...current, large: true, draft }),
    );

    const deletable = (line: Line) => line.insert !== undefined || (line.key !== null && !stagedOf(line)?.deleted);
    const checked = lines.filter((line) => ticked.has(line.id));
    /** The ticked rows, else the focused cell's. */
    const targets = () => {
        const focused = selected && lineOf(selected.line);
        return (checked.length ? checked : focused ? [focused] : []).filter(deletable);
    };

    const deleteRows = useStableCallback((gone: Line[]) => {
        if (frozen || !gone.length) return;
        const dropped = new Set(gone.map((line) => line.insert?.id));
        editing?.stage((current) =>
            gone.reduce(
                (next, line) => (line.insert ? next : changeRow(next, line, (row) => ({ ...row, deleted: true }))),
                {
                    ...current,
                    inserts: current.inserts.filter((entry) => !dropped.has(entry.id)),
                },
            ),
        );
        setTicked(NONE);
        setOpen(null);
    });

    const restore = useStableCallback((line: Line) =>
        editing?.stage((current) => changeRow(current, line, (row) => ({ ...row, deleted: false }))),
    );

    const nextDraft = useRef(Date.now());
    const insertRow = useStableCallback((values: Record<string, string | null>) => {
        if (frozen || !editing) return;
        const id = nextDraft.current++;
        editing.stage((current) => ({ ...current, inserts: [{ id, values }, ...current.inserts] }));
        const open = columns.map((column) => columnsMeta.get(column));
        const required = open.findIndex(
            (info) => info && info.blank === 'required' && !info.locked && values[info.name] === undefined,
        );
        const first = open.findIndex((info) => info && !info.locked && info.blank !== 'auto');
        const column = required >= 0 ? required : Math.max(first, 0);
        const position = { line: draftRow(id), column };
        const info = open[column];
        // A duplicate is already filled in, and a popover has nothing to hang from yet.
        if (Object.keys(values).length || !info || info.locked || isLarge(info.type, undefined)) select(position);
        else {
            setSelected(position);
            setOpen(position);
        }
    });

    const duplicate = (line: Line) => {
        const values: Record<string, string | null> = {};
        columns.forEach((column, index) => {
            const info = columnsMeta.get(column);
            const { value } = describe(line, index);
            const skipped = !info || info.locked || info.blank === 'auto' || meta?.identity.includes(column);
            if (!skipped && value !== undefined) values[column] = editedText(value);
        });
        insertRow(values);
    };

    const setNull = useStableCallback((line: Line, column: number) => {
        const { writable, editable, info } = describe(line, column);
        if (!writable || !info?.nullable) return;
        if (editable) stageValue(line, column, null);
    });

    const paste = useStableCallback((event: ClipboardEvent<HTMLDivElement>, line: Line, column: number) => {
        // An open editor pastes for itself.
        if (event.target !== event.currentTarget) return;
        const { editable, info } = describe(line, column);
        if (!editable || !info) return;
        event.preventDefault();
        const text = event.clipboardData.getData('text').replace(/\r?\n$/, '');
        const value = normalize(info.type, text, info.nullable);
        const wrong = validate(info.type, value, info.nullable);
        if (wrong) toast.error(wrong);
        else stageValue(line, column, value);
    });

    const copyValue = (line: Line, column: number) => {
        const { value } = describe(line, column);
        void copyText(value == null ? 'NULL' : plainText(value)).then((ok) => ok && toast.success('Copied'));
    };

    const onCellKey = useStableCallback((event: KeyboardEvent<HTMLDivElement>, line: Line, column: number) => {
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
        if (command && event.altKey && event.code === 'KeyN') {
            setNull(line, column);
        } else if (command && event.key.toLowerCase() === 'c') {
            copyValue(line, column);
        } else if (command && event.key === 'Backspace') {
            deleteRows(targets());
        } else if (command || event.altKey) {
            return;
        } else if (moves[event.key]) {
            const to = moves[event.key]();
            // Past the last cell, Tab goes on to whatever follows the grid.
            if (to) select(to);
            else if (event.key === 'Tab') return;
        } else if (event.key === 'Enter' && event.shiftKey) {
            if (describe(line, column).editable) setOpen({ ...from, large: true });
            else activate(line, column);
        } else if (event.key === 'Enter' || event.key === 'F2') {
            activate(line, column);
        } else if (event.key === ' ' && line.row) {
            inspect(line, column);
        } else if (event.key.length === 1 && event.key !== ' ' && describe(line, column).writable) {
            activate(line, column, event.key);
        } else {
            return;
        }
        event.preventDefault();
    });

    const openMenu = useStableCallback((event: MouseEvent<HTMLDivElement>, line: Line, column: number) => {
        // An open editor keeps the browser's own menu.
        if (event.target !== event.currentTarget && !event.currentTarget.contains(event.target as Node)) return;
        if ((event.target as HTMLElement).closest('[data-studio-editor]')) return;
        event.preventDefault();
        const box = event.currentTarget.getBoundingClientRect();
        const pointed = event.clientX > 0 || event.clientY > 0;
        setSelected({ line: line.id, column });
        setMenu({
            line: line.id,
            column,
            x: pointed ? event.clientX : box.left + 8,
            y: pointed ? event.clientY : box.bottom,
        });
    });

    const focus = useStableCallback((line: Line, column: number) => {
        setSelected((current) =>
            current?.line === line.id && current.column === column ? current : { line: line.id, column },
        );
        onFocusColumn?.(columns[column]);
    });

    const tick = useStableCallback((line: Line, on: boolean, range: boolean) => {
        const next = new Set(ticked);
        const to = lines.findIndex(({ id }) => id === line.id);
        const start = range ? lines.findIndex(({ id }) => id === anchor.current) : -1;
        const from = start < 0 ? to : start;
        for (const { id } of lines.slice(Math.min(from, to), Math.max(from, to) + 1)) {
            if (on) next.add(id);
            else next.delete(id);
        }
        anchor.current = line.id;
        setTicked(next);
    });

    const [api] = useState<GridApi>(() => ({
        focus,
        activate,
        inspect,
        key: onCellKey,
        paste,
        menu: openMenu,
        commit,
        cancel,
        expand,
        tick,
        restore,
    }));

    const show = useStableCallback((target: Jump) => {
        const at = rows.findIndex((row) => rowKey(row) === target.row);
        const line = drafts.find(({ id }) => id === target.row)?.id ?? (at >= 0 ? String(at) : null);
        if (line === null) return;
        if (at >= 0) pagination.setPage(Math.floor(at / pagination.pageSize) + 1);
        const column = Math.max(columns.indexOf(target.column ?? ''), 0);
        setSelected({ line, column });
        // Once the page it is on has been drawn.
        window.setTimeout(() => element({ line, column })?.focus(), 30);
    });
    useEffect(() => {
        if (jump) show(jump);
    }, [jump, show]);

    /** Lets the value panel edit the cell it was opened from, under the same rules as the grid. */
    const inspectedEdit = () => {
        const line = cell?.line === undefined ? undefined : lineOf(cell.line);
        if (!cell || !line) return undefined;
        const { editable, value, info } = describe(line, cell.index);
        if (!editable) return undefined;
        return {
            initial: (line.insert ? value : editedText(value)) as Draft,
            type: info?.type ?? '',
            nullable: info?.nullable ?? false,
            onApply: (next: Draft) => {
                if (next !== undefined) stageValue(line, cell.index, next);
                setCell(null);
                select({ line: line.id, column: cell.index });
            },
        };
    };

    const menuGroups = (): CellAction[][] => {
        const line = menu && lineOf(menu.line);
        if (!menu || !line) return [];
        const { column } = menu;
        const { name, value, info, writable, modified } = describe(line, column);
        const staged = stagedOf(line);
        const filter = (exclude: boolean) =>
            line.row && onFilter && info ? filterFor(name, info.type, value, exclude) : null;
        const keep = filter(false);
        const drop = filter(true);
        const icon = 'size-3.5';
        const action = (label: string, Icon: typeof Copy, run: () => void, destructive?: boolean) => ({
            label,
            icon: <Icon className={icon} />,
            run,
            destructive,
        });
        const revertible = modified || (line.insert !== undefined && value !== undefined);
        return [
            [
                ...(writable ? [action('Edit', Pencil, () => activate(line, column))] : []),
                ...(writable ? [action('Open large editor', Maximize2, () => setOpen({ ...menu, large: true }))] : []),
                ...(writable && info?.nullable ? [action('Set NULL', Eraser, () => setNull(line, column))] : []),
                ...(writable && revertible
                    ? [action('Revert cell', Undo2, () => stageValue(line, column, undefined))]
                    : []),
            ],
            [
                action('Copy', Copy, () => copyValue(line, column)),
                ...(keep ? [action('Filter by this value', ListFilter, () => onFilter?.(keep))] : []),
                ...(drop ? [action('Exclude this value', ListX, () => onFilter?.(drop))] : []),
            ],
            editing
                ? [
                      action('Duplicate row', CopyPlus, () => duplicate(line)),
                      ...(staged && !frozen
                          ? [
                                action('Revert row', RotateCcw, () =>
                                    editing.stage((current) => {
                                        const others = { ...current.rows };
                                        delete others[line.key as string];
                                        return { ...current, rows: others };
                                    }),
                                ),
                            ]
                          : []),
                      ...(deletable(line) ? [action('Delete row', Trash2, () => deleteRows([line]), true)] : []),
                  ]
                : [],
        ];
    };

    // The rows as read from the database, like the toolbar's export; staged edits are not in them.
    const checkedRows = () => checked.flatMap((line) => (line.row ? [line.row] : []));
    const copyRows = async (text: string, what: string) => {
        if (await copyText(text)) toast.success(`Copied ${checkedRows().length} ${what}`);
    };
    const selection: RowSelection | null = checked.length
        ? {
              count: checked.length,
              onClear: () => setTicked(NONE),
              onCopyJson: () => void copyRows(toJson(columns, checkedRows()), 'rows as JSON'),
              onCopyInsert:
                  insert &&
                  (() =>
                      void copyRows(
                          checkedRows()
                              .map((row) => insert(columns, row))
                              .join('\n'),
                          'INSERT statements',
                      )),
              onExport: (format) => {
                  const file = `${name}-selected.${format}`;
                  if (format === 'csv') download(file, 'text/csv', toCsv(columns, checkedRows()));
                  else download(file, 'application/json', toJson(columns, checkedRows()));
              },
          }
        : null;

    const blocked = !editing
        ? (uneditable ?? 'This table cannot be edited')
        : editing.frozen
          ? 'Busy, one moment'
          : null;
    const gone = targets();
    const allChecked = lines.length > 0 && checked.length === lines.length;
    // One cell is in the tab order: the selected one, or the first while it is not on screen.
    const reachable = lines.some(({ id }) => id === selected?.line) ? selected : { line: lines[0]?.id, column: 0 };

    return (
        <div ref={grid} className="flex min-h-0 flex-1 flex-col">
            {actionsSlot
                ? createPortal(
                      <>
                          {selection && <SelectionActions selection={selection} />}
                          <RowActions
                              insert={{ why: blocked, run: () => insertRow({}) }}
                              remove={{
                                  why: blocked ?? (gone.length ? null : 'Select a row or cell to delete'),
                                  count: checked.length ? gone.length : 0,
                                  run: () => deleteRows(gone),
                              }}
                          />
                      </>,
                      actionsSlot,
                  )
                : actionsSlot === undefined &&
                  selection && (
                      <div className="@container/data flex h-9 shrink-0 items-center justify-end border-b border-border/60 bg-muted/30 px-2">
                          <SelectionActions selection={selection} />
                      </div>
                  )}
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
                                disabled={lines.length === 0}
                                onCheckedChange={() => {
                                    anchor.current = null;
                                    setTicked(allChecked ? NONE : new Set(lines.map((line) => line.id)));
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
                    const id = line.insert ? line.id : line.key;
                    return (
                        <GridRow
                            key={line.id}
                            line={line}
                            columns={columns}
                            rules={rules}
                            staged={stagedOf(line)}
                            selected={selected?.line === line.id ? selected.column : null}
                            tabStop={reachable?.line === line.id ? reachable.column : null}
                            editor={open?.line === line.id ? open : null}
                            ticked={ticked.has(line.id)}
                            failure={failure && id !== null && failure.row === id ? failure : null}
                            api={api}
                        />
                    );
                })}
            </DataTable>
            {lines.length === 0 && (
                <TableEmpty className="shrink-0 rounded-none border-0 bg-transparent py-6" title="No rows" />
            )}
            {menu && (
                <CellMenu
                    at={menu}
                    groups={menuGroups()}
                    onClose={() => {
                        element(menu)?.focus();
                        setMenu(null);
                    }}
                />
            )}
            <CellSheet cell={cell} onClose={() => setCell(null)} sql={sql} insert={insert} edit={inspectedEdit()} />
        </div>
    );
}
