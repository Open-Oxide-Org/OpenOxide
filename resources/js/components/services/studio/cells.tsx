/** How a value reads in the grid, and the panel that shows one in full. */
import { Braces, Copy, Pencil, SquareCode } from 'lucide-react';
import { useState } from 'react';
import { copyText } from '../../../lib/clipboard';
import { toast } from '../../../lib/toast';
import { JsonCode, JsonInline } from '../../shared/JsonCode';
import { Button } from '../../ui/button';
import { Sheet, SheetContent, SheetDescription, SheetFooter, SheetHeader, SheetTitle } from '../../ui/sheet';
import { rowObject } from './export';
import { ValueForm, type ValueFormProps } from './ValueForm';

export interface InspectedCell {
    columns: string[];
    values: unknown[];
    index: number;
    row: number;
    /** Which of the grid's rows it was opened from. */
    line?: string;
}

/**
 * The JSON text of an object or array. Text that already is JSON is returned as it came: parsing and
 * printing it again would round its large numbers.
 */
export function jsonText(value: unknown): string | null {
    if (value !== null && typeof value === 'object') return JSON.stringify(value);
    if (typeof value !== 'string' || value.length > 200_000 || !/^\s*[{[]/.test(value)) return null;
    try {
        JSON.parse(value);
        return value;
    } catch {
        return null;
    }
}

export function isJson(text: string): boolean {
    try {
        JSON.parse(text);
        return true;
    } catch {
        return false;
    }
}

const jsonTokens = (json: string) => json.match(/"(?:\\.|[^"\\])*"|[{}[\],:]|[^\s{}[\],:"]+/g) ?? [];

/** Valid JSON without its whitespace, each token exactly as written. */
export const compactJson = (json: string) => jsonTokens(json).join('');

/** Indents valid JSON by moving its tokens apart, leaving each one exactly as written. */
export function indentJson(json: string): string {
    const tokens = jsonTokens(json);
    let depth = 0;
    const line = () => `\n${'  '.repeat(depth)}`;
    return tokens
        .map((token, index) => {
            if (token === '{' || token === '[') {
                const empty = tokens[index + 1] === (token === '{' ? '}' : ']');
                depth++;
                return empty ? token : token + line();
            }
            if (token === '}' || token === ']') {
                const empty = tokens[index - 1] === (token === '}' ? '{' : '[');
                depth--;
                return empty ? token : line() + token;
            }
            if (token === ',') return token + line();
            return token === ':' ? ': ' : token;
        })
        .join('');
}

/** Cells come from a JSON body, so anything that is not a string prints as JSON. */
export const plainText = (value: unknown) => (typeof value === 'string' ? value : JSON.stringify(value ?? null));

export function CellValue({ value }: { value: unknown }) {
    if (value === null || value === undefined) return <span className="text-muted-foreground/60 italic">NULL</span>;
    const json = jsonText(value);
    if (json) return <JsonInline value={json} />;
    if (typeof value === 'number' || typeof value === 'boolean')
        return <span className="text-sky-700 dark:text-sky-300">{plainText(value)}</span>;
    return <span>{plainText(value)}</span>;
}

async function copy(text: string) {
    if (await copyText(text)) toast.success('Copied');
}

export function CellSheet({
    cell,
    onClose,
    sql,
    insert,
    edit,
}: {
    cell: InspectedCell | null;
    onClose: () => void;
    /** SQL engines can also copy the whole row. */
    sql?: boolean;
    insert?: (columns: string[], values: unknown[]) => string;
    /** Set while this value can be changed. */
    edit?: Omit<ValueFormProps, 'label' | 'onCancel'>;
}) {
    // Kept after closing so the panel still has content while it slides out.
    const [shown, setShown] = useState(cell);
    const [editing, setEditing] = useState(false);
    if (cell && cell !== shown) {
        setShown(cell);
        setEditing(false);
    }
    const value = shown?.values[shown.index];
    const json = jsonText(value);
    const text = json ? indentJson(json) : value == null ? 'NULL' : plainText(value);

    return (
        <Sheet open={cell !== null} onOpenChange={(open) => !open && onClose()}>
            <SheetContent side="right" className="w-full sm:max-w-xl">
                <SheetHeader className="pr-20">
                    <SheetTitle className="truncate font-mono">{shown?.columns[shown.index]}</SheetTitle>
                    <SheetDescription>Row {(shown?.row ?? 0) + 1}</SheetDescription>
                </SheetHeader>
                {edit && !editing && (
                    <Button
                        variant="ghost"
                        size="icon-sm"
                        className="absolute top-3.5 right-12"
                        aria-label="Edit value"
                        title="Edit value"
                        onClick={() => setEditing(true)}
                    >
                        <Pencil />
                    </Button>
                )}
                {edit && editing ? (
                    <ValueForm {...edit} label={shown?.columns[shown.index] ?? ''} onCancel={() => setEditing(false)} />
                ) : json ? (
                    <JsonCode value={text} className="min-h-0 flex-1" />
                ) : (
                    <pre className="min-h-0 flex-1 overflow-auto p-6 font-mono text-xs leading-5 break-words whitespace-pre-wrap">
                        {text}
                    </pre>
                )}
                {!(edit && editing) && (
                    <SheetFooter className="flex-wrap gap-2">
                        {sql && shown && (
                            <Button
                                variant="outline"
                                size="sm"
                                onClick={() =>
                                    void copy(JSON.stringify(rowObject(shown.columns, shown.values), null, 2))
                                }
                            >
                                <Braces />
                                Copy row as JSON
                            </Button>
                        )}
                        {insert && shown && (
                            <Button
                                variant="outline"
                                size="sm"
                                onClick={() => void copy(insert(shown.columns, shown.values))}
                            >
                                <SquareCode />
                                Copy row as INSERT
                            </Button>
                        )}
                        <Button variant="outline" size="sm" onClick={() => void copy(text)}>
                            <Copy />
                            Copy value
                        </Button>
                    </SheetFooter>
                )}
            </SheetContent>
        </Sheet>
    );
}
