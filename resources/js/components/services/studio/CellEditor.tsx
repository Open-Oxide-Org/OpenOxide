/**
 * The ways to edit a cell: flush inside it, as a true/false switch, from a list, or in a popover for
 * long text. Whatever hangs outside the cell is portalled and marked `data-studio-editor`.
 */
import { CalendarClock, Maximize2 } from 'lucide-react';
import { type FocusEvent, type KeyboardEvent, type ReactNode, type RefObject, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { Button } from '../../ui/button';
import { Popover, PopoverContent } from '../../ui/popover';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
import { columnKind, type MomentKind, normalize, nowText, pickerValue, spliceMoment, validate } from './validate';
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

const leftEditor = (event: FocusEvent) =>
    !(event.relatedTarget instanceof Element && event.relatedTarget.closest('[data-studio-editor]'));
const isSave = (event: KeyboardEvent) => (event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's';
const isSetNull = (event: KeyboardEvent) => (event.ctrlKey || event.metaKey) && event.altKey && event.code === 'KeyN';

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

/** A panel hung under the cell, which leaves focus where it is. */
function Under({
    anchor,
    className,
    children,
}: {
    anchor: RefObject<HTMLDivElement | null>;
    className?: string;
    children: ReactNode;
}) {
    return (
        <Popover open>
            <PopoverContent
                data-studio-editor
                anchor={anchor}
                initialFocus={false}
                finalFocus={false}
                className={cn('w-auto p-2', className)}
            >
                {children}
            </PopoverContent>
        </Popover>
    );
}

export function InlineEditor(
    props: EditorProps & { type: string; typed?: string; nullable: boolean; onExpand: (draft: Draft) => void },
) {
    const { label, initial, type, typed, nullable, onExpand } = props;
    const [text, setText] = useState(typed ?? initial ?? '');
    const [isNull, setNull] = useState(initial === null && typed === undefined);
    const [touched, setTouched] = useState(typed !== undefined);
    const [error, setError] = useState<string | null>(null);
    const frame = useRef<HTMLDivElement>(null);
    const input = useRef<HTMLInputElement>(null);
    const { commit, cancel } = useCommitOnce(props);
    const expanding = useRef(false);
    const kind = columnKind(type);
    const moment: MomentKind | null = kind === 'date' || kind === 'time' || kind === 'datetime' ? kind : null;

    const draft = (): Draft => {
        if (!touched) return undefined;
        if (isNull) return null;
        const value = normalize(type, text, nullable);
        // Emptied again, a new row's cell goes back to its default.
        return initial === undefined && text === '' && value !== text ? undefined : value;
    };

    /** Keeps a bad value on screen while the user is here, and stages it marked when they leave. */
    const finish = (move: Move) => {
        const value = draft();
        const wrong = value === undefined ? null : validate(type, value, nullable);
        if (wrong && move !== 'blur') {
            setError(wrong);
            return false;
        }
        commit(value, move);
        return true;
    };

    const change = (next: string) => {
        setText(next);
        setNull(false);
        setTouched(true);
        setError(null);
    };
    const putNull = (next: boolean) => {
        setNull(next);
        setTouched(true);
        setError(null);
        input.current?.focus();
    };

    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        if (event.nativeEvent.isComposing) return;
        if (isSave(event)) {
            event.preventDefault();
            // Carries on to the save once the value is staged.
            if (!finish('stay')) event.stopPropagation();
            return;
        }
        if (isSetNull(event)) {
            if (nullable) putNull(true);
        } else if (event.key === 'Escape') cancel();
        else if (event.key === 'Enter' && event.shiftKey) {
            expanding.current = true;
            onExpand(draft());
        } else if (event.key === 'Enter') finish('down');
        else if (event.key === 'Tab') finish(event.shiftKey ? 'left' : 'right');
        else return;
        event.preventDefault();
        event.stopPropagation();
    };

    return (
        <div
            ref={frame}
            data-studio-editor
            className={cn(box, 'gap-0.5 pr-1', error && 'ring-destructive')}
            onKeyDown={onKeyDown}
            onBlur={(event) => !expanding.current && leftEditor(event) && finish('blur')}
        >
            <input
                ref={input}
                autoFocus
                value={isNull ? '' : text}
                aria-label={label}
                aria-invalid={error !== null}
                placeholder={isNull ? 'NULL' : initial === undefined && !touched ? 'DEFAULT' : 'Empty string'}
                spellCheck={false}
                autoComplete="off"
                // A typed character starts the value, so the caret goes after it.
                onFocus={(event) => typed === undefined && !touched && event.currentTarget.select()}
                onChange={(event) => change(event.target.value)}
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
                    title="Set NULL (Ctrl+Alt+N)"
                    onMouseDown={keepFocus}
                    onClick={() => putNull(!isNull)}
                >
                    NULL
                </button>
            )}
            {(moment || error) && (
                <Under anchor={frame}>
                    {moment && (
                        <div className="flex items-center gap-1">
                            <CalendarClock aria-hidden className="size-3.5 text-muted-foreground" />
                            <input
                                type={moment === 'datetime' ? 'datetime-local' : moment}
                                step={1}
                                aria-label={`Pick ${moment === 'datetime' ? 'date and time' : moment}`}
                                value={isNull ? '' : pickerValue(text, moment)}
                                onChange={(event) =>
                                    event.target.value && change(spliceMoment(text, event.target.value, moment))
                                }
                                className="h-7 rounded-md border border-input bg-card px-1.5 font-mono text-xs text-foreground outline-none [color-scheme:light] focus-visible:ring-2 focus-visible:ring-ring/40 dark:[color-scheme:dark]"
                            />
                            <Button
                                variant="outline"
                                size="sm"
                                className="h-7"
                                onMouseDown={keepFocus}
                                onClick={() => change(nowText(moment, type))}
                            >
                                Now
                            </Button>
                        </div>
                    )}
                    {error && (
                        <p role="alert" className={cn('max-w-64 px-1 text-xs text-destructive', moment && 'mt-1')}>
                            {error}
                        </p>
                    )}
                </Under>
            )}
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
    // -1 while nothing is chosen: an untouched DEFAULT must never turn into a value.
    const [picked, setPicked] = useState(() => {
        const wanted = options.findIndex((option) => option.key === typed?.toLowerCase());
        return wanted >= 0 ? wanted : options.findIndex((option) => option.value === initial);
    });
    const { commit, cancel } = useCommitOnce(props);
    const value = (): Draft => (picked < 0 ? undefined : options[picked].value);
    const focused = Math.max(picked, 0);

    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const wanted = options.findIndex((option) => option.key === event.key.toLowerCase());
        if (isSave(event)) {
            event.preventDefault();
            commit(value(), 'stay');
            return;
        }
        if (isSetNull(event)) {
            if (nullable) setPicked(options.length - 1);
        } else if (event.ctrlKey || event.metaKey || event.altKey) return;
        else if (event.key === 'Escape') cancel();
        else if (event.key === 'Enter') commit(value(), 'down');
        else if (event.key === 'Tab') commit(value(), event.shiftKey ? 'left' : 'right');
        else if (event.key === 'ArrowRight' || event.key === ' ') setPicked((picked + 1) % options.length);
        else if (event.key === 'ArrowLeft') setPicked((Math.max(picked, 0) + options.length - 1) % options.length);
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
                    tabIndex={index === focused ? 0 : -1}
                    ref={index === focused ? (node) => node?.focus() : undefined}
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

export function EnumEditor(props: EditorProps & { values: string[]; nullable: boolean; typed?: string }) {
    const { label, initial, values, nullable, typed } = props;
    const [search, setSearch] = useState(typed ?? '');
    const [active, setActive] = useState<number | null>(null);
    const frame = useRef<HTMLDivElement>(null);
    const { commit, cancel } = useCommitOnce(props);
    const options: (string | null)[] = [
        ...values.filter((value) => value.toLowerCase().includes(search.trim().toLowerCase())),
        ...(nullable && !search ? [null] : []),
    ];
    // Until the user moves or searches, the value on screen is the highlighted one, and DEFAULT has none.
    const current = active ?? (search ? 0 : options.indexOf(initial as string | null));
    const chosen = (): Draft => (current < 0 || current >= options.length ? undefined : options[current]);

    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        if (event.nativeEvent.isComposing) return;
        if (isSave(event)) {
            event.preventDefault();
            commit(chosen(), 'stay');
            return;
        }
        if (isSetNull(event)) {
            if (nullable) commit(null, 'stay');
        } else if (event.key === 'Escape') cancel();
        else if (event.key === 'Enter') commit(chosen(), 'down');
        else if (event.key === 'Tab') commit(chosen(), event.shiftKey ? 'left' : 'right');
        else if (event.key === 'ArrowDown') setActive(Math.min(current + 1, options.length - 1));
        else if (event.key === 'ArrowUp') setActive(Math.max(current - 1, 0));
        else return;
        event.preventDefault();
        event.stopPropagation();
    };

    return (
        <div
            ref={frame}
            data-studio-editor
            className={box}
            onKeyDown={onKeyDown}
            onBlur={(event) => leftEditor(event) && commit(undefined, 'blur')}
        >
            <input
                autoFocus
                value={search}
                aria-label={label}
                placeholder={initial === undefined ? 'DEFAULT' : (initial ?? 'NULL')}
                spellCheck={false}
                autoComplete="off"
                onChange={(event) => {
                    setSearch(event.target.value);
                    setActive(null);
                }}
                className="h-full min-w-0 flex-1 bg-transparent px-3 font-mono text-xs outline-none placeholder:text-muted-foreground/70"
            />
            <Under anchor={frame} className="max-h-56 min-w-(--anchor-width) p-1">
                <div role="listbox" aria-label={`${label} values`}>
                    {options.map((option, index) => (
                        <button
                            key={option === null ? '\0null' : option}
                            type="button"
                            role="option"
                            aria-selected={index === current}
                            tabIndex={-1}
                            ref={index === current ? (node) => node?.scrollIntoView({ block: 'nearest' }) : undefined}
                            onMouseDown={keepFocus}
                            onClick={() => commit(option, 'stay')}
                            className={cn(
                                'block w-full cursor-pointer rounded-md px-2 py-1 text-left font-mono text-xs hover:bg-muted',
                                index === current && 'bg-muted',
                                option === null && 'text-muted-foreground italic',
                            )}
                        >
                            {option ?? 'NULL'}
                        </button>
                    ))}
                    {options.length === 0 && <p className="px-2 py-1 text-xs text-muted-foreground">No matches.</p>}
                </div>
            </Under>
        </div>
    );
}

export function LargeEditor(props: EditorProps & { type: string; nullable: boolean }) {
    const { label, initial, type, nullable } = props;
    const { commit, cancel } = useCommitOnce(props);
    const [full, setFull] = useState(false);
    const [start, setStart] = useState(initial);
    const draft = useRef(initial);
    const frame = useRef<HTMLDivElement>(null);
    const form = {
        label,
        initial: start,
        type,
        nullable,
        onApply: (value: Draft) => commit(value === undefined && start !== initial ? start : value, 'stay'),
        onDraft: (next: string | null) => (draft.current = next),
    };

    return (
        <div ref={frame} data-studio-editor className={cn(box, 'pointer-events-none bg-transparent')}>
            {full ? (
                <Sheet open onOpenChange={(open) => !open && cancel()}>
                    <SheetContent side="right" className="w-full sm:max-w-xl">
                        <SheetHeader>
                            <SheetTitle className="truncate font-mono">{label}</SheetTitle>
                            <SheetDescription>{type || 'Value'} · Ctrl/⌘ + Enter to apply</SheetDescription>
                        </SheetHeader>
                        <ValueForm {...form} />
                    </SheetContent>
                </Sheet>
            ) : (
                // Only Escape and the buttons close it, so a stray click never throws typing away.
                <Popover open onOpenChange={(open, details) => !open && details.reason === 'escape-key' && cancel()}>
                    <PopoverContent
                        data-studio-editor
                        anchor={frame}
                        aria-label={`Edit ${label}`}
                        className="pointer-events-auto flex h-72 w-[min(30rem,calc(100vw-1rem))] flex-col overflow-hidden p-0"
                    >
                        <div className="flex shrink-0 items-center gap-2 border-b border-border/60 py-1 pr-1 pl-3 text-xs">
                            <span className="min-w-0 truncate font-mono font-medium">{label}</span>
                            <span className="mr-auto shrink-0 text-muted-foreground">{type}</span>
                            <Button
                                variant="ghost"
                                size="icon-sm"
                                aria-label="Open in side panel"
                                title="Open in side panel"
                                onClick={() => {
                                    setStart(draft.current);
                                    setFull(true);
                                }}
                            >
                                <Maximize2 className="size-3.5" />
                            </Button>
                        </div>
                        <ValueForm {...form} onCancel={cancel} compact />
                    </PopoverContent>
                </Popover>
            )}
        </div>
    );
}
