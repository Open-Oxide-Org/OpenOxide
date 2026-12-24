/** The three ways to edit a cell: flush inside it, as a true/false switch, or in a panel for long text. */
import { Maximize2 } from 'lucide-react';
import { type KeyboardEvent, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
import { ValueForm } from './ValueForm';

/** `null` is SQL NULL; `undefined` leaves the cell as it was. */
export type Draft = string | null | undefined;
/** Where the selection goes once the editor closes; `stay` keeps it, `blur` leaves focus where it went. */
export type Move = 'down' | 'left' | 'right' | 'stay' | 'blur';

interface EditorProps {
    label: string;
    /** `undefined` for a new row's cell that still takes the default. */
    initial: Draft;
    onCommit: (value: Draft, move: Move) => void;
    onCancel: () => void;
}

const box = 'absolute inset-0 z-10 flex items-center bg-background ring-2 ring-primary ring-inset';
const chip =
    'flex h-5 shrink-0 cursor-pointer items-center justify-center rounded px-1.5 font-sans text-[10px] font-semibold text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/50';
const chipOn = 'bg-primary/15 text-foreground hover:bg-primary/15';
// Keeps the input focused until the click lands.
const keepFocus = (event: { preventDefault: () => void }) => event.preventDefault();

/** Commits once, however many of Enter, Tab, blur and a button ask for it. */
function useCommitOnce({ onCommit, onCancel }: EditorProps) {
    const done = useRef(false);
    const once = (act: () => void) => {
        if (done.current) return;
        done.current = true;
        act();
    };
    return {
        commit: (value: Draft, move: Move) => once(() => onCommit(value, move)),
        cancel: () => once(onCancel),
    };
}

export function InlineEditor(
    props: EditorProps & { typed?: string; nullable: boolean; onExpand: (draft: Draft) => void },
) {
    const { label, initial, typed, nullable, onExpand } = props;
    const [text, setText] = useState(typed ?? initial ?? '');
    const [isNull, setNull] = useState(initial === null && typed === undefined);
    const [touched, setTouched] = useState(typed !== undefined);
    const input = useRef<HTMLInputElement>(null);
    const { commit, cancel } = useCommitOnce(props);
    const expanding = useRef(false);
    const draft = (): Draft => (!touched ? undefined : isNull ? null : text);

    const onKeyDown = (event: KeyboardEvent<HTMLInputElement>) => {
        if (event.nativeEvent.isComposing) return;
        if (event.key === 'Escape') cancel();
        else if (event.key === 'Enter') commit(draft(), 'down');
        else if (event.key === 'Tab') commit(draft(), event.shiftKey ? 'left' : 'right');
        else return;
        event.preventDefault();
        event.stopPropagation();
    };

    return (
        <div data-studio-editor className={cn(box, 'gap-0.5 pr-1')}>
            <input
                ref={input}
                autoFocus
                value={isNull ? '' : text}
                aria-label={label}
                placeholder={isNull ? 'NULL' : initial === undefined && !touched ? 'DEFAULT' : 'Empty string'}
                spellCheck={false}
                autoComplete="off"
                // A typed character starts the value, so the caret goes after it.
                onFocus={(event) => typed === undefined && event.currentTarget.select()}
                onChange={(event) => {
                    setText(event.target.value);
                    setNull(false);
                    setTouched(true);
                }}
                onKeyDown={onKeyDown}
                onBlur={() => !expanding.current && commit(draft(), 'blur')}
                className={cn(
                    'h-full min-w-0 flex-1 bg-transparent pl-3 font-mono text-xs outline-none placeholder:text-muted-foreground/70',
                    isNull && 'placeholder:italic',
                )}
            />
            {nullable && (
                <button
                    type="button"
                    tabIndex={-1}
                    className={cn(chip, isNull && chipOn)}
                    aria-pressed={isNull}
                    aria-label="Set NULL"
                    title="Set NULL"
                    onMouseDown={keepFocus}
                    onClick={() => {
                        setNull(!isNull);
                        setTouched(true);
                        input.current?.focus();
                    }}
                >
                    NULL
                </button>
            )}
            <button
                type="button"
                tabIndex={-1}
                className={cn(chip, 'px-1')}
                aria-label="Open large editor"
                title="Open large editor"
                onMouseDown={keepFocus}
                onClick={() => {
                    expanding.current = true;
                    onExpand(draft());
                }}
            >
                <Maximize2 className="size-3" />
            </button>
        </div>
    );
}

export function BooleanEditor(props: EditorProps & { numeric: boolean; nullable: boolean; typed?: string }) {
    const { label, initial, numeric, nullable, typed } = props;
    const options: { label: string; value: string | null; key: string }[] = [
        { label: 'true', value: numeric ? '1' : 'true', key: 't' },
        { label: 'false', value: numeric ? '0' : 'false', key: 'f' },
        ...(nullable ? [{ label: 'NULL', value: null, key: 'n' }] : []),
    ];
    const [picked, setPicked] = useState(() => {
        const wanted = options.findIndex((option) => option.key === typed?.toLowerCase());
        const current = options.findIndex((option) => option.value === initial);
        return wanted >= 0 ? wanted : Math.max(current, 0);
    });
    const { commit, cancel } = useCommitOnce(props);
    const value = () => options[picked].value;

    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const wanted = options.findIndex((option) => option.key === event.key.toLowerCase());
        if (event.key === 'Escape') cancel();
        else if (event.key === 'Enter') commit(value(), 'down');
        else if (event.key === 'Tab') commit(value(), event.shiftKey ? 'left' : 'right');
        else if (event.key === 'ArrowRight' || event.key === ' ') setPicked((picked + 1) % options.length);
        else if (event.key === 'ArrowLeft') setPicked((picked + options.length - 1) % options.length);
        else if (wanted >= 0) setPicked(wanted);
        else return;
        event.preventDefault();
        event.stopPropagation();
    };

    return (
        <div
            data-studio-editor
            role="radiogroup"
            aria-label={label}
            className={cn(box, 'gap-1 px-2')}
            onKeyDown={onKeyDown}
            onBlur={(event) => {
                if (event.currentTarget.contains(event.relatedTarget)) return;
                // Leaving without choosing changes nothing.
                commit(undefined, 'blur');
            }}
        >
            {options.map((option, index) => (
                <button
                    key={option.label}
                    type="button"
                    role="radio"
                    aria-checked={index === picked}
                    tabIndex={index === picked ? 0 : -1}
                    ref={index === picked ? (node) => node?.focus() : undefined}
                    className={cn(chip, 'font-mono text-[11px]', index === picked && chipOn)}
                    onMouseDown={keepFocus}
                    onClick={() => commit(option.value, 'stay')}
                >
                    {option.label}
                </button>
            ))}
        </div>
    );
}

export function LargeEditor(props: EditorProps & { type: string; nullable: boolean }) {
    const { label, initial, type, nullable } = props;
    const { commit, cancel } = useCommitOnce(props);

    return (
        <Sheet open onOpenChange={(open) => !open && cancel()}>
            <SheetContent side="right" className="w-full sm:max-w-xl">
                <SheetHeader>
                    <SheetTitle className="truncate font-mono">{label}</SheetTitle>
                    <SheetDescription>{type || 'Value'} · Ctrl/⌘ + Enter to apply</SheetDescription>
                </SheetHeader>
                <ValueForm
                    label={label}
                    initial={initial}
                    type={type}
                    nullable={nullable}
                    onApply={(value) => commit(value, 'stay')}
                    onCancel={cancel}
                />
            </SheetContent>
        </Sheet>
    );
}
