import { CalendarIcon } from 'lucide-react';
import { useId, useState } from 'react';
import { type IsoDay, isIsoDay, parseIsoDay, toIsoDay } from '../../lib/calendarDate';
import { cn } from '../../lib/utils';
import { Button } from './button';
import { Calendar } from './calendar';
import { INPUT_SURFACE_CLS } from './input';
import { Popover, PopoverContent, PopoverTrigger } from './popover';

interface DatePickerProps {
    id?: string;
    /** `YYYY-MM-DD`, or empty while nothing is chosen. */
    value: string;
    onValueChange: (value: string) => void;
    min?: IsoDay;
    max?: IsoDay;
    /** Shown while nothing is chosen, so say what that means: "Never expires". */
    placeholder?: string;
    /** Offers Clear once a day is chosen. */
    clearable?: boolean;
    disabled?: boolean;
    className?: string;
    'aria-label'?: string;
}

function DatePicker({
    id,
    value,
    onValueChange,
    min,
    max,
    placeholder = 'Pick a date',
    clearable = true,
    disabled = false,
    className,
    'aria-label': ariaLabel,
}: DatePickerProps) {
    const [open, setOpen] = useState(false);
    const textId = useId();
    const selected = isIsoDay(value) ? value : null;
    const today = toIsoDay(new Date());
    const todayAllowed = !(min && today < min) && !(max && today > max);

    const pick = (day: string) => {
        onValueChange(day);
        setOpen(false);
    };

    return (
        <Popover open={open} onOpenChange={setOpen}>
            <PopoverTrigger
                id={id}
                disabled={disabled}
                aria-label={ariaLabel}
                aria-describedby={textId}
                className={cn(
                    INPUT_SURFACE_CLS,
                    'cursor-pointer items-center gap-2 text-left select-none aria-expanded:border-foreground/40 aria-expanded:ring-2 aria-expanded:ring-ring/30',
                    className,
                )}
            >
                <CalendarIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                <span
                    id={textId}
                    className={cn('min-w-0 flex-1 truncate tabular-nums', !selected && 'text-muted-foreground')}
                >
                    {selected
                        ? parseIsoDay(selected).toLocaleDateString(undefined, {
                              year: 'numeric',
                              month: 'short',
                              day: 'numeric',
                          })
                        : placeholder}
                </span>
            </PopoverTrigger>
            <PopoverContent aria-label={ariaLabel ?? 'Choose a date'} className="w-auto border-input p-3">
                <Calendar autoFocus value={selected} min={min} max={max} onSelect={pick} />
                <div className="-mx-3 mt-2 -mb-3 flex items-center border-t border-border px-3 py-2">
                    {clearable && (
                        <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            className="-ml-1 h-7 px-2 text-muted-foreground"
                            disabled={!selected}
                            onClick={() => pick('')}
                        >
                            Clear
                        </Button>
                    )}
                    <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="-mr-1 ml-auto h-7 px-2"
                        disabled={!todayAllowed}
                        onClick={() => pick(today)}
                    >
                        Today
                    </Button>
                </div>
            </PopoverContent>
        </Popover>
    );
}

export { DatePicker };
