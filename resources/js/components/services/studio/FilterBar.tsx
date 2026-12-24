import { Check, X } from 'lucide-react';
import { type FormEvent, useState } from 'react';
import { Button } from '../../ui/button';
import { SearchSelect } from '../../ui/search-select';
import { type Filter, FILTER_OPERATORS, type FilterOperator, takesValue } from './sql';

const select = 'h-7 rounded-md px-2 font-mono';

export function FilterBar({
    columns,
    applied,
    onApply,
}: {
    columns: string[];
    applied: Filter | null;
    onApply: (filter: Filter | null) => void;
}) {
    const [draft, setDraft] = useState<Filter>(applied ?? { column: '', operator: '=', value: '' });
    const column = columns.includes(draft.column) ? draft.column : (columns[0] ?? '');
    const valued = takesValue(draft.operator);

    const submit = (event: FormEvent) => {
        event.preventDefault();
        if (column) onApply({ ...draft, column });
    };

    return (
        <form
            aria-label="Filter rows"
            onSubmit={submit}
            className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-border/60 px-2 py-1"
        >
            <SearchSelect
                aria-label="Filter column"
                className={`${select} min-w-0 flex-1 basis-[calc(100%-9rem)] sm:w-44 sm:flex-none sm:basis-auto`}
                searchPlaceholder="Search columns…"
                value={column}
                onValueChange={(next) => setDraft({ ...draft, column: next })}
                options={columns.map((name) => ({ value: name, label: name }))}
            />
            <SearchSelect
                aria-label="Filter operator"
                className={`${select} w-32 shrink-0`}
                searchable={false}
                value={draft.operator}
                onValueChange={(next) => setDraft({ ...draft, operator: next as FilterOperator })}
                options={FILTER_OPERATORS.map((operator) => ({ value: operator, label: operator }))}
            />
            {valued && (
                <input
                    aria-label="Filter value"
                    value={draft.value}
                    onChange={(event) => setDraft({ ...draft, value: event.target.value })}
                    placeholder="Value"
                    spellCheck={false}
                    autoComplete="off"
                    className="h-7 min-w-0 flex-1 basis-32 rounded-md border border-input bg-card px-2 font-mono text-xs outline-none placeholder:text-muted-foreground/70 focus-visible:border-foreground/40 focus-visible:ring-2 focus-visible:ring-ring/30 sm:max-w-72"
                />
            )}
            <div className="ml-auto flex items-center gap-0.5 sm:ml-0">
                <Button
                    type="submit"
                    variant="outline"
                    size="icon-sm"
                    aria-label="Apply filter"
                    title="Apply filter (Enter)"
                    disabled={!column}
                >
                    <Check />
                </Button>
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Clear filter"
                    title="Clear filter"
                    disabled={!applied && !draft.value}
                    onClick={() => {
                        setDraft({ column, operator: '=', value: '' });
                        if (applied) onApply(null);
                    }}
                >
                    <X />
                </Button>
            </div>
        </form>
    );
}
