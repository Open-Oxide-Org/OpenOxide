/** The Data view's filter: a pill that opens one condition's form, and a chip for each applied. */
import { ListFilter, X } from 'lucide-react';
import { type FormEvent, type RefObject, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { Popover, PopoverContent, PopoverTrigger } from '../../ui/popover';
import { SearchSelect } from '../../ui/search-select';
import { type Filter, type FilterOperator, listValues, operatorsFor, takesValue } from './sql';
import { columnKind, validate } from './validate';

const select = 'h-7 w-full rounded-md px-2 font-mono';
/** How many chips the toolbar's width has room for; the rest are behind `+N`. */
const CHIP_ROOM = ['hidden @md/data:flex', 'hidden @3xl/data:flex'];

/** Why the database would refuse this condition, checked before it is asked. */
function wrongValue({ operator, value }: Filter, type: string): string | null {
    if (!takesValue(operator) || /contains|with/.test(operator)) return null;
    const values = operator === 'in' ? listValues(value) : [value];
    if (!values.length) return 'A value is required';
    for (const entry of values) {
        const wrong = validate(type, entry, false);
        if (wrong) return wrong;
    }
    return null;
}

const describe = ({ column, operator, value }: Filter) =>
    takesValue(operator) ? `${column} ${operator} ${value === '' ? "''" : value}` : `${column} ${operator}`;

function Chip({
    filter,
    invalid,
    className,
    onEdit,
    onRemove,
}: {
    filter: Filter;
    invalid: boolean;
    className?: string;
    onEdit: () => void;
    onRemove: () => void;
}) {
    const text = describe(filter);
    return (
        <span
            data-filter-chip
            className={cn(
                'h-6 max-w-56 min-w-0 items-center rounded-md border bg-card font-mono text-xs',
                invalid ? 'border-destructive/60 bg-destructive/10 text-destructive' : 'border-border text-foreground',
                className ?? 'flex',
            )}
        >
            <button
                type="button"
                title={`Edit filter: ${text}`}
                onClick={onEdit}
                className="min-w-0 flex-1 cursor-pointer truncate rounded-l-md pr-1 pl-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
                {text}
            </button>
            <button
                type="button"
                aria-label={`Remove filter ${text}`}
                title="Remove filter"
                onClick={onRemove}
                className="grid h-full w-5 shrink-0 cursor-pointer place-items-center rounded-r-md opacity-60 outline-none hover:opacity-100 focus-visible:ring-2 focus-visible:ring-ring/50"
            >
                <X className="size-3" />
            </button>
        </span>
    );
}

interface FilterColumn {
    name: string;
    type: string;
}

function FilterForm({
    columns,
    initial,
    value: valueRef,
    onSubmit,
}: {
    columns: FilterColumn[];
    initial: Filter;
    value: RefObject<HTMLInputElement | null>;
    onSubmit: (filter: Filter) => void;
}) {
    const [draft, setDraft] = useState(initial);
    const [error, setError] = useState<string | null>(null);
    const typeOf = (name: string) => columns.find((column) => column.name === name)?.type ?? '';
    const type = typeOf(draft.column);
    const change = (next: Partial<Filter>) => {
        setDraft((current) => ({ ...current, ...next }));
        setError(null);
    };
    const apply = useRef<HTMLButtonElement>(null);
    /** After a pick, so Enter applies rather than opening the list again. */
    const moveOn = () => window.setTimeout(() => (valueRef.current ?? apply.current)?.focus(), 50);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        const wrong = wrongValue(draft, type);
        if (wrong) return setError(wrong);
        onSubmit(draft);
    };

    return (
        <form aria-label="Filter rows" onSubmit={submit} className="flex flex-col gap-1.5">
            <SearchSelect
                aria-label="Filter column"
                className={select}
                searchable
                searchPlaceholder="Search columns…"
                value={draft.column}
                onValueChange={(column) => {
                    const allowed = operatorsFor(typeOf(column));
                    // Another kind of column starts from its own default, so text is searched with `contains`.
                    const same = allowed.join() === operatorsFor(type).join();
                    change({ column, operator: same ? draft.operator : allowed[0] });
                    moveOn();
                }}
                options={columns.map((column) => ({ value: column.name, label: column.name }))}
            />
            <SearchSelect
                aria-label="Filter operator"
                className={select}
                searchable={false}
                value={draft.operator}
                onValueChange={(operator) => {
                    change({ operator: operator as FilterOperator });
                    moveOn();
                }}
                options={operatorsFor(type).map((operator) => ({ value: operator, label: operator }))}
            />
            {takesValue(draft.operator) && (
                <input
                    ref={valueRef}
                    aria-label="Filter value"
                    aria-invalid={error !== null}
                    value={draft.value}
                    onChange={(event) => change({ value: event.target.value })}
                    placeholder={draft.operator === 'in' ? 'a, b, c' : columnKind(type) === 'json' ? 'Text' : 'Value'}
                    spellCheck={false}
                    autoComplete="off"
                    className="h-7 rounded-md border border-input bg-card px-2 font-mono text-xs outline-none placeholder:text-muted-foreground/70 focus-visible:border-foreground/40 focus-visible:ring-2 focus-visible:ring-ring/30 aria-invalid:border-destructive"
                />
            )}
            {error && (
                <p role="alert" className="text-xs text-destructive">
                    {error}
                </p>
            )}
            <Button ref={apply} type="submit" size="sm" className="h-7 self-end" disabled={!draft.column}>
                Apply
            </Button>
        </form>
    );
}

export function FilterBar({
    columns,
    applied,
    invalid,
    focused,
    onApply,
}: {
    columns: FilterColumn[];
    applied: Filter[];
    /** The database refused these, so the rows on screen are not narrowed by them. */
    invalid: boolean;
    /** The column of the grid's focused cell, which a new condition starts on. */
    focused: RefObject<string | null>;
    onApply: (filters: Filter[]) => void;
}) {
    /** The chip being edited, or a new condition. */
    const [editing, setEditing] = useState<number | 'new' | null>(null);
    const [initial, setInitial] = useState<Filter>({ column: '', operator: 'contains', value: '' });
    const [listed, setListed] = useState(false);
    const value = useRef<HTMLInputElement>(null);

    const open = (which: number | 'new') => {
        const wanted = columns.find((column) => column.name === focused.current) ?? columns[0];
        setInitial(
            which === 'new'
                ? { column: wanted?.name ?? '', operator: operatorsFor(wanted?.type ?? '')[0], value: '' }
                : applied[which],
        );
        setListed(false);
        setEditing(which);
    };
    const remove = (index: number) => onApply(applied.filter((_, at) => at !== index));
    const submit = (filter: Filter) => {
        onApply(editing === 'new' ? [...applied, filter] : applied.map((old, at) => (at === editing ? filter : old)));
        setEditing(null);
    };
    const count = applied.length;

    return (
        <>
            <Popover open={editing !== null} onOpenChange={(next) => (next ? open('new') : setEditing(null))}>
                <PopoverTrigger
                    render={
                        <Button
                            variant="ghost"
                            size="sm"
                            className="h-7 shrink-0 gap-1 px-1.5 text-muted-foreground"
                            aria-label="Add filter"
                            title="Add filter"
                            disabled={!columns.length}
                        >
                            <ListFilter className="size-3.5" />
                            <span className="@max-xl/data:hidden">Filter</span>
                        </Button>
                    }
                />
                <PopoverContent className="w-64 p-2" initialFocus={value}>
                    <FilterForm
                        key={String(editing)}
                        columns={columns}
                        initial={initial}
                        value={value}
                        onSubmit={submit}
                    />
                </PopoverContent>
            </Popover>
            {applied.slice(0, CHIP_ROOM.length).map((filter, index) => (
                <Chip
                    key={`${index}:${describe(filter)}`}
                    filter={filter}
                    invalid={invalid}
                    className={CHIP_ROOM[index]}
                    onEdit={() => open(index)}
                    onRemove={() => remove(index)}
                />
            ))}
            {count > 0 && (
                <Popover open={listed} onOpenChange={setListed}>
                    <PopoverTrigger
                        render={
                            <Button
                                variant="outline"
                                size="sm"
                                className={cn(
                                    'h-6 shrink-0 px-1.5 font-mono',
                                    invalid && 'border-destructive/60 text-destructive',
                                    count === 1 && '@md/data:hidden',
                                    count === 2 && '@3xl/data:hidden',
                                )}
                                aria-label={`All ${count} filters`}
                                title="All filters"
                            >
                                <span className="@md/data:hidden">+{count}</span>
                                <span className="hidden @md/data:inline @3xl/data:hidden">+{count - 1}</span>
                                <span className="hidden @3xl/data:inline">+{count - 2}</span>
                            </Button>
                        }
                    />
                    <PopoverContent className="flex w-64 flex-col gap-1 p-2">
                        {applied.map((filter, index) => (
                            <Chip
                                key={`${index}:${describe(filter)}`}
                                filter={filter}
                                invalid={invalid}
                                className="flex w-full max-w-none shrink-0"
                                onEdit={() => open(index)}
                                onRemove={() => remove(index)}
                            />
                        ))}
                    </PopoverContent>
                </Popover>
            )}
            {count > 0 && (
                <Button
                    variant="ghost"
                    size="icon-sm"
                    className="size-6 shrink-0 text-muted-foreground"
                    aria-label="Clear all filters"
                    title="Clear all filters"
                    onClick={() => onApply([])}
                >
                    <X className="size-3.5" />
                </Button>
            )}
        </>
    );
}
