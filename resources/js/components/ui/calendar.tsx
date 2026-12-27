import { ChevronDownIcon, ChevronLeftIcon, ChevronRightIcon } from 'lucide-react';
import { type KeyboardEvent, useEffect, useRef, useState } from 'react';
import { addDays, addMonths, clampDay, type IsoDay, monthWeeks, parseIsoDay, toIsoDay } from '../../lib/calendarDate';
import { cn } from '../../lib/utils';
import { Button } from './button';

const WEEKDAYS = [
    ['Su', 'Sunday'],
    ['Mo', 'Monday'],
    ['Tu', 'Tuesday'],
    ['We', 'Wednesday'],
    ['Th', 'Thursday'],
    ['Fr', 'Friday'],
    ['Sa', 'Saturday'],
];
const MONTHS = Array.from({ length: 12 }, (_, month) =>
    new Date(2000, month, 1).toLocaleDateString('en-US', { month: 'short' }),
);

const cell =
    'relative flex cursor-pointer items-center justify-center rounded-md text-xs tabular-nums transition-colors duration-100 outline-none select-none focus-visible:ring-2 focus-visible:ring-ring/60 disabled:cursor-not-allowed aria-disabled:cursor-not-allowed';
const idle = 'text-foreground hover:bg-accent';
const chosen = 'bg-primary font-medium text-primary-foreground hover:bg-primary/90';
const unavailable = 'text-muted-foreground/40';

interface CalendarProps {
    value: IsoDay | null;
    onSelect: (day: IsoDay) => void;
    min?: IsoDay;
    max?: IsoDay;
    /** Puts focus on the chosen day as the calendar appears. */
    autoFocus?: boolean;
    className?: string;
}

function Calendar({ value, onSelect, min, max, autoFocus = false, className }: CalendarProps) {
    const today = toIsoDay(new Date());
    const [cursor, setCursor] = useState(() => clampDay(value ?? today, min, max));
    const [pickingMonth, setPickingMonth] = useState(false);
    const [lastValue, setLastValue] = useState(value);
    const grid = useRef<HTMLDivElement>(null);
    const focusCursor = useRef(autoFocus);

    if (value !== lastValue) {
        setLastValue(value);
        if (value) setCursor(clampDay(value, min, max));
    }

    useEffect(() => {
        if (!focusCursor.current) return;
        focusCursor.current = false;
        grid.current?.querySelector<HTMLElement>('[tabindex="0"]')?.focus();
    }, [cursor, pickingMonth]);

    const outOfRange = (day: IsoDay) => (min !== undefined && day < min) || (max !== undefined && day > max);
    const monthOutOfRange = (month: string) =>
        (min !== undefined && month < min.slice(0, 7)) || (max !== undefined && month > max.slice(0, 7));

    const month = cursor.slice(0, 7);
    const year = cursor.slice(0, 4);
    const step = pickingMonth ? 12 : 1;
    const unit = pickingMonth ? 'year' : 'month';
    const canStep = (count: number) => {
        const target = addMonths(cursor, count);
        return pickingMonth
            ? !(min && target.slice(0, 4) < min.slice(0, 4)) && !(max && target.slice(0, 4) > max.slice(0, 4))
            : !monthOutOfRange(target.slice(0, 7));
    };

    const moveTo = (day: IsoDay) => {
        const next = clampDay(day, min, max);
        if (next === cursor) return;
        focusCursor.current = true;
        setCursor(next);
    };

    const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
        const weekday = parseIsoDay(cursor).getDay();
        const across = pickingMonth ? addMonths : addDays;
        const down = pickingMonth ? 3 : 7;
        if (event.key === 'ArrowLeft') moveTo(across(cursor, -1));
        else if (event.key === 'ArrowRight') moveTo(across(cursor, 1));
        else if (event.key === 'ArrowUp') moveTo(across(cursor, -down));
        else if (event.key === 'ArrowDown') moveTo(across(cursor, down));
        else if (event.key === 'PageUp') moveTo(addMonths(cursor, event.shiftKey ? -12 : -step));
        else if (event.key === 'PageDown') moveTo(addMonths(cursor, event.shiftKey ? 12 : step));
        else if (event.key === 'Home' && !pickingMonth) moveTo(addDays(cursor, -weekday));
        else if (event.key === 'End' && !pickingMonth) moveTo(addDays(cursor, 6 - weekday));
        else return;
        event.preventDefault();
    };

    const heading = pickingMonth
        ? year
        : parseIsoDay(cursor).toLocaleDateString('en-US', { month: 'long', year: 'numeric' });

    return (
        <div data-slot="calendar" className={cn('w-63 select-none', className)}>
            <div className="flex h-8 items-center justify-between">
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    className="text-muted-foreground"
                    aria-label={`Previous ${unit}`}
                    title={`Previous ${unit}`}
                    disabled={!canStep(-step)}
                    onClick={() => setCursor(clampDay(addMonths(cursor, -step), min, max))}
                >
                    <ChevronLeftIcon />
                </Button>
                <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 gap-1 px-2 text-[13px] tabular-nums"
                    aria-expanded={pickingMonth}
                    onClick={() => setPickingMonth(!pickingMonth)}
                >
                    <span aria-live="polite">{heading}</span>
                    <ChevronDownIcon
                        className={cn('text-muted-foreground transition-transform', pickingMonth && 'rotate-180')}
                    />
                </Button>
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    className="text-muted-foreground"
                    aria-label={`Next ${unit}`}
                    title={`Next ${unit}`}
                    disabled={!canStep(step)}
                    onClick={() => setCursor(clampDay(addMonths(cursor, step), min, max))}
                >
                    <ChevronRightIcon />
                </Button>
            </div>

            {/* Both views share one height, so the popover never jumps. */}
            <div ref={grid} className="mt-2 h-61" onKeyDown={onKeyDown}>
                {pickingMonth ? (
                    <div role="group" aria-label={`Months of ${year}`} className="grid h-full grid-cols-3 gap-1.5">
                        {MONTHS.map((label, index) => {
                            const key = `${year}-${String(index + 1).padStart(2, '0')}`;
                            const isChosen = value?.slice(0, 7) === key;
                            const disabled = monthOutOfRange(key);
                            return (
                                <button
                                    key={key}
                                    type="button"
                                    disabled={disabled}
                                    tabIndex={key === month ? 0 : -1}
                                    aria-pressed={isChosen}
                                    aria-current={key === today.slice(0, 7) ? 'date' : undefined}
                                    className={cn(
                                        cell,
                                        disabled ? unavailable : isChosen ? chosen : idle,
                                        !isChosen &&
                                            key === today.slice(0, 7) &&
                                            'font-semibold ring-1 ring-foreground/25 ring-inset',
                                    )}
                                    onClick={() => {
                                        focusCursor.current = true;
                                        setCursor(
                                            clampDay(addMonths(cursor, index + 1 - Number(month.slice(5))), min, max),
                                        );
                                        setPickingMonth(false);
                                    }}
                                >
                                    {label}
                                </button>
                            );
                        })}
                    </div>
                ) : (
                    <div role="grid" aria-label={heading}>
                        <div role="row" className="grid h-7 grid-cols-7 items-center">
                            {WEEKDAYS.map(([short, full]) => (
                                <span
                                    key={short}
                                    role="columnheader"
                                    aria-label={full}
                                    className="text-center text-[11px] font-medium text-muted-foreground"
                                >
                                    {short}
                                </span>
                            ))}
                        </div>
                        {monthWeeks(cursor).map((week) => (
                            <div key={week[0]} role="row" className="grid grid-cols-7">
                                {week.map((day) => {
                                    const isChosen = day === value;
                                    const disabled = outOfRange(day);
                                    return (
                                        <div key={day} role="gridcell" aria-selected={isChosen} className="p-0.5">
                                            <button
                                                type="button"
                                                tabIndex={day === cursor ? 0 : -1}
                                                disabled={disabled}
                                                aria-label={parseIsoDay(day).toLocaleDateString('en-US', {
                                                    dateStyle: 'full',
                                                })}
                                                aria-current={day === today ? 'date' : undefined}
                                                className={cn(
                                                    cell,
                                                    'size-8',
                                                    disabled
                                                        ? unavailable
                                                        : isChosen
                                                          ? chosen
                                                          : day.startsWith(month)
                                                            ? idle
                                                            : 'text-muted-foreground/70 hover:bg-accent hover:text-foreground',
                                                    !isChosen &&
                                                        day === today &&
                                                        'font-semibold ring-1 ring-foreground/25 ring-inset',
                                                )}
                                                onClick={() => onSelect(day)}
                                            >
                                                {Number(day.slice(8))}
                                                {day === today && (
                                                    <span
                                                        aria-hidden
                                                        className={cn(
                                                            'absolute bottom-1 size-1 rounded-full',
                                                            isChosen ? 'bg-primary-foreground' : 'bg-primary',
                                                        )}
                                                    />
                                                )}
                                            </button>
                                        </div>
                                    );
                                })}
                            </div>
                        ))}
                    </div>
                )}
            </div>
        </div>
    );
}

export { Calendar };
