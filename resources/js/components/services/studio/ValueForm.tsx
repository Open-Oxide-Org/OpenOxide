/** Edits one value in a side panel: raw text, so a large number is never parsed and rounded. */
import { Braces } from 'lucide-react';
import { type KeyboardEvent, useEffect, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { SheetFooter } from '../../ui/sheet';
import { YamlCodeEditor } from '../../YamlCodeEditor';
import { compactJson, indentJson, isJson, jsonText } from './cells';

export interface ValueFormProps {
    label: string;
    /** `null` is SQL NULL; `undefined` is a new row's cell that still takes the default. */
    initial: string | null | undefined;
    /** The column's type. */
    type: string;
    nullable: boolean;
    /** `undefined` leaves the cell as it was. */
    onApply: (value: string | null | undefined) => void;
    onCancel: () => void;
}

export function ValueForm({ label, initial, type, nullable, onApply, onCancel }: ValueFormProps) {
    const jsonColumn = /^json/i.test(type);
    const json = jsonColumn || (initial != null && jsonText(initial) !== null);
    const [start] = useState(() => {
        if (initial == null) return '';
        // Only a JSON column may be re-indented: in a text column the whitespace is part of the value.
        // A JSON string arrives without its quotes.
        return jsonColumn ? indentJson(isJson(initial) ? initial : JSON.stringify(initial)) : initial;
    });
    const [text, setText] = useState(start);
    const [isNull, setNull] = useState(initial === null);
    const [error, setError] = useState<string | null>(null);
    const body = useRef<HTMLDivElement>(null);

    useEffect(() => {
        // CodeMirror mounts a frame late, after the panel has taken focus for itself.
        const timer = window.setTimeout(
            () => body.current?.querySelector<HTMLElement>('textarea, .cm-content')?.focus(),
            50,
        );
        return () => window.clearTimeout(timer);
    }, []);

    const change = (next: string) => {
        setText(next);
        setNull(false);
        setError(null);
    };

    const apply = () => {
        if (isNull) return onApply(initial === null ? undefined : null);
        if (initial === undefined && text === '') return onApply(undefined);
        if (jsonColumn) {
            if (!isJson(text)) return setError('This is not valid JSON.');
            // Re-indenting alone is not an edit.
            const unchanged = initial !== null && compactJson(text) === compactJson(start);
            return onApply(unchanged ? undefined : compactJson(text));
        }
        onApply(initial !== null && text === start ? undefined : text);
    };

    // Captured before CodeMirror, which would otherwise insert a blank line.
    const onKeyDown = (event: KeyboardEvent) => {
        if (event.key !== 'Enter' || !(event.ctrlKey || event.metaKey)) return;
        event.preventDefault();
        event.stopPropagation();
        apply();
    };

    return (
        // Ctrl/⌘ + Enter applies from the buttons below too.
        <div className="contents" onKeyDownCapture={onKeyDown}>
            <div ref={body} className="flex min-h-0 flex-1 flex-col">
                {json ? (
                    <YamlCodeEditor
                        value={isNull ? '' : text}
                        onChange={change}
                        language="json"
                        placeholder={isNull ? 'NULL' : ''}
                        wrap
                        className="min-h-0 flex-1 [&_.cm-editor]:text-xs!"
                    />
                ) : (
                    <textarea
                        aria-label={label}
                        value={isNull ? '' : text}
                        placeholder={isNull ? 'NULL' : 'Empty string'}
                        spellCheck={false}
                        onChange={(event) => change(event.target.value)}
                        className="min-h-0 flex-1 resize-none bg-card p-6 font-mono text-xs leading-5 outline-none placeholder:text-muted-foreground/70"
                    />
                )}
                {error && (
                    <p
                        role="alert"
                        className="border-t border-border/60 bg-destructive/5 px-6 py-2 text-xs text-destructive"
                    >
                        {error}
                    </p>
                )}
            </div>
            <SheetFooter className="flex-wrap gap-2">
                <div className="mr-auto flex items-center gap-2">
                    {nullable && (
                        <Button
                            variant="outline"
                            size="sm"
                            aria-label="Set NULL"
                            aria-pressed={isNull}
                            className={cn('font-mono', isNull && 'bg-primary/15 hover:bg-primary/15')}
                            onClick={() => {
                                setNull(!isNull);
                                setError(null);
                            }}
                        >
                            NULL
                        </Button>
                    )}
                    {json && (
                        <Button
                            variant="outline"
                            size="icon-sm"
                            className="size-8"
                            aria-label="Format JSON"
                            title="Format JSON"
                            disabled={isNull}
                            onClick={() =>
                                isJson(text) ? change(indentJson(text)) : setError('This is not valid JSON.')
                            }
                        >
                            <Braces />
                        </Button>
                    )}
                </div>
                <Button variant="outline" size="sm" onClick={onCancel}>
                    Cancel
                </Button>
                <Button size="sm" title="Apply (Ctrl/⌘ + Enter)" onClick={apply}>
                    Apply
                </Button>
            </SheetFooter>
        </div>
    );
}
