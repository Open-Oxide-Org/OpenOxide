import { cn } from '../../lib/utils';

/** The look of a switch, for a button that already carries the role. */
export function Switch({ checked }: { checked: boolean }) {
    return (
        <span
            className={cn(
                'flex h-4 w-7 shrink-0 rounded-full p-0.5 transition-colors',
                checked ? 'bg-primary' : 'bg-muted-foreground/40',
            )}
        >
            <span
                className={cn(
                    'size-3 rounded-full transition-transform',
                    checked ? 'translate-x-3 bg-primary-foreground' : 'bg-background',
                )}
            />
        </span>
    );
}

// Temporary preview toggle, floating so it stays out of the header and sidebar.
export function SampleDataToggle({ checked, onChange }: { checked: boolean; onChange: (checked: boolean) => void }) {
    return (
        <button
            type="button"
            role="switch"
            aria-checked={checked}
            onClick={() => onChange(!checked)}
            className="fixed right-4 bottom-4 z-40 flex cursor-pointer items-center gap-2 rounded-full border border-border bg-popover py-1.5 pr-2 pl-3 text-xs font-medium text-popover-foreground shadow-lg"
        >
            Sample data
            <Switch checked={checked} />
        </button>
    );
}
