/** One row of the Data grid, memoised so that moving the selection re-renders only the rows it touches. */
import { Maximize2, Undo2 } from 'lucide-react';
import { type ClipboardEvent, type KeyboardEvent, type MouseEvent, memo, type ReactNode, useRef } from 'react';
import { cn } from '../../../lib/utils';
import { Checkbox } from '../../ui/checkbox';
import { Td, Tr } from '../../ui/table';
import { BooleanEditor, type Draft, EnumEditor, InlineEditor, LargeEditor, type Move } from './CellEditor';
import { CellValue, jsonText, plainText } from './cells';
import type { RowChange, TableChanges, TableColumn } from './sql';
import { columnKind, validate } from './validate';

/** Longer values may have been cut short on the way here, and saving one back would lose the rest. */
export const LONGEST_EDITABLE = 60_000;
/** Longer values, and any with line breaks, are edited in a popover rather than inside the cell. */
const LONGEST_INLINE = 120;

const rowButton =
    'grid size-5 shrink-0 cursor-pointer place-items-center rounded text-muted-foreground outline-none hover:bg-foreground/10 focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50';
/** The cell draws its own box, so it needs the whole of the table cell. */
const bare = 'p-0! items-stretch!';
const dirtyCorner =
    'after:pointer-events-none after:absolute after:top-0 after:right-0 after:border-4 after:border-transparent after:border-t-warning-solid after:border-r-warning-solid';
const tones = {
    new: 'bg-success-bg shadow-[inset_3px_0_0_var(--success-solid)]',
    deleted: 'bg-danger-bg shadow-[inset_3px_0_0_var(--danger-solid)]',
    failed: 'bg-danger-bg shadow-[inset_3px_0_0_var(--danger-solid)]',
    edited: 'shadow-[inset_3px_0_0_var(--warning-solid)]',
};
const BLANKS = { default: 'DEFAULT', auto: 'AUTO', null: 'NULL', required: 'REQUIRED' };

/** A row on screen: one of the new ones, or one read from the table. */
export interface Line {
    id: string;
    row?: unknown[];
    insert?: TableChanges['inserts'][number];
    number: number;
    /** The row's identity, `null` when it cannot be changed. */
    key: string | null;
}

export interface OpenCell {
    line: string;
    column: number;
    large?: boolean;
    typed?: string;
    draft?: Draft;
}

/** What every cell of the grid is judged by. */
export interface CellRules {
    meta: ReadonlyMap<string, TableColumn>;
    /** Whether the table's rows can be told apart at all. */
    editing: boolean;
    /** Locked, saving or loading: staged changes stay marked but cannot be touched. */
    frozen: boolean;
    /** MySQL and libSQL keep booleans as 1 and 0. */
    numeric: boolean;
}

export const editedText = (value: unknown) => (value === null || value === undefined ? null : plainText(value));

export function describeCell(
    line: Line,
    name: string,
    column: number,
    staged: RowChange | undefined,
    rules: CellRules,
) {
    const original = line.row?.[column];
    const modified = staged !== undefined && name in staged.values;
    const value = line.insert ? line.insert.values[name] : modified ? staged.values[name] : original;
    const info = rules.meta.get(name);
    const tooLong = original != null && plainText(original).length >= LONGEST_EDITABLE;
    const reason = !rules.editing ? null : (info?.locked ?? (tooLong ? 'Too long to edit here' : null));
    /** Editable once nothing freezes the grid. */
    const writable =
        rules.editing && !reason && (line.insert !== undefined || (line.key !== null && staged?.deleted !== true));
    return { name, info, original, modified, value, reason, writable, editable: writable && !rules.frozen };
}

/** Whether a cell is too much to edit inside itself. */
export function isLarge(type: string, value: unknown): boolean {
    const text = value == null ? '' : plainText(value);
    return (
        columnKind(type) === 'json' || text.includes('\n') || text.length > LONGEST_INLINE || jsonText(value) !== null
    );
}

export interface GridApi {
    focus: (line: Line, column: number) => void;
    activate: (line: Line, column: number, typed?: string) => void;
    inspect: (line: Line, column: number) => void;
    key: (event: KeyboardEvent<HTMLDivElement>, line: Line, column: number) => void;
    paste: (event: ClipboardEvent<HTMLDivElement>, line: Line, column: number) => void;
    menu: (event: MouseEvent<HTMLDivElement>, line: Line, column: number) => void;
    commit: (line: Line, column: number, value: Draft, move: Move) => void;
    cancel: (line: Line, column: number) => void;
    expand: (draft: Draft) => void;
    tick: (line: Line, on: boolean, range: boolean) => void;
    restore: (line: Line) => void;
}

interface GridRowProps {
    line: Line;
    columns: string[];
    rules: CellRules;
    staged: RowChange | undefined;
    selected: number | null;
    /** The one cell of the grid that is in the tab order, when it is in this row. */
    tabStop: number | null;
    editor: OpenCell | null;
    ticked: boolean;
    /** What a save said about this row. */
    failure: { column: string | null; message: string } | null;
    api: GridApi;
}

export const GridRow = memo(function GridRow({
    line,
    columns,
    rules,
    staged,
    selected,
    tabStop,
    editor,
    ticked,
    failure,
    api,
}: GridRowProps) {
    /** Whether Shift was held for the click in progress. */
    const shift = useRef(false);
    const deleted = staged?.deleted === true;
    const tone = failure ? 'failed' : line.insert ? 'new' : deleted ? 'deleted' : staged ? 'edited' : null;

    const renderCell = (name: string, column: number): ReactNode => {
        const { info, value, modified, reason, editable, writable } = describeCell(line, name, column, staged, rules);
        const current = selected === column;
        const open = editor?.column === column && editable ? editor : null;
        const { type = '', nullable = false, options, blank = 'default' } = info ?? {};
        const staging = modified || (line.insert !== undefined && value !== undefined);
        const wrong =
            staging && !deleted
                ? validate(type, value as string | null, nullable)
                : failure?.column === name
                  ? failure.message
                  : null;
        const shared = {
            label: name,
            initial: (open?.draft !== undefined ? open.draft : line.insert ? value : editedText(value)) as Draft,
            onCommit: (next: Draft, move: Move) => api.commit(line, column, next, move),
            onCancel: () => api.cancel(line, column),
        };
        const boolean = columnKind(type) === 'boolean';

        return (
            <div
                data-cell={`${line.id}:${column}`}
                tabIndex={tabStop === column ? 0 : -1}
                aria-selected={current}
                aria-invalid={wrong !== null || undefined}
                aria-label={`${name}: ${value === undefined ? BLANKS[blank] : value === null ? 'NULL' : plainText(value).slice(0, 80)}`}
                title={wrong ?? reason ?? undefined}
                onFocus={() => api.focus(line, column)}
                onClick={() => {
                    // A second tap stands in for the double-click that touch screens lack.
                    if (current && !open && window.matchMedia('(pointer: coarse)').matches) api.activate(line, column);
                }}
                onDoubleClick={() => !open && api.activate(line, column)}
                onKeyDown={(event) => api.key(event, line, column)}
                onPaste={(event) => api.paste(event, line, column)}
                onContextMenu={(event) => api.menu(event, line, column)}
                className={cn(
                    'group/cell relative flex min-h-9 w-full cursor-default items-center gap-1 px-3 outline-none select-none',
                    current && 'bg-primary/5 ring-2 ring-primary ring-inset',
                    modified && !deleted && dirtyCorner,
                    wrong !== null && 'ring-2 ring-destructive ring-inset',
                )}
            >
                <span className="min-w-0 flex-1 truncate">
                    {value === undefined ? (
                        <span
                            className={cn(
                                'italic',
                                blank === 'required' && writable ? 'text-warning' : 'text-muted-foreground/60',
                            )}
                        >
                            {BLANKS[blank]}
                        </span>
                    ) : (
                        <CellValue value={value} />
                    )}
                </span>
                {line.row && !open && (
                    <button
                        type="button"
                        tabIndex={-1}
                        className={cn(rowButton, 'hidden group-hover/cell:grid', current && 'grid')}
                        title="View value (Space)"
                        aria-label="View value"
                        onClick={() => api.inspect(line, column)}
                        onDoubleClick={(event) => event.stopPropagation()}
                    >
                        <Maximize2 className="size-3" />
                    </button>
                )}
                {open &&
                    (open.large ? (
                        <LargeEditor {...shared} type={type} nullable={nullable} />
                    ) : boolean ? (
                        <BooleanEditor {...shared} numeric={rules.numeric} nullable={nullable} typed={open.typed} />
                    ) : options ? (
                        <EnumEditor {...shared} values={options} nullable={nullable} typed={open.typed} />
                    ) : (
                        <InlineEditor
                            {...shared}
                            type={type}
                            typed={open.typed}
                            nullable={nullable}
                            onExpand={api.expand}
                        />
                    ))}
            </div>
        );
    };

    return (
        <Tr selected={ticked}>
            <Td height={36} className={cn('justify-center px-0!', tone && tones[tone])}>
                <span
                    className="flex select-none"
                    onClickCapture={(event) => (shift.current = event.shiftKey)}
                    // Shift+click would otherwise drag a text selection across the rows.
                    onMouseDown={(event) => event.shiftKey && event.preventDefault()}
                >
                    <Checkbox
                        aria-label={line.insert ? 'Select new row' : `Select row ${line.number + 1}`}
                        checked={ticked}
                        onCheckedChange={(on) => api.tick(line, on, shift.current)}
                    />
                </span>
            </Td>
            <Td muted mono height={36} className={cn(line.insert && 'bg-success-bg', deleted && 'bg-danger-bg')}>
                {line.insert ? (
                    <span className="min-w-6 text-[10px] font-semibold text-success">NEW</span>
                ) : (
                    <span className="min-w-6">{line.number + 1}</span>
                )}
                {deleted && (
                    <button
                        type="button"
                        disabled={rules.frozen}
                        className={cn(rowButton, 'text-danger')}
                        title="Keep row"
                        aria-label={`Keep row ${line.number + 1}`}
                        onClick={() => api.restore(line)}
                    >
                        <Undo2 className="size-3" />
                    </button>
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
                    {renderCell(name, column)}
                </Td>
            ))}
        </Tr>
    );
});
