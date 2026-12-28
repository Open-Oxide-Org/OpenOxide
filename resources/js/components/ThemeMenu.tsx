import { Moon, Palette, Sun } from 'lucide-react';
import { setAppearance, useDarkMode } from '../lib/appearance';

const triggerClass =
    'flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40';

export function ModeToggle() {
    const dark = useDarkMode();
    const next = dark ? 'light' : 'dark';
    const label = `Switch to ${next} mode`;

    return (
        <button
            type="button"
            aria-label={label}
            title={label}
            onClick={() => setAppearance({ mode: next })}
            className={triggerClass}
        >
            {dark ? <Moon className="size-4" strokeWidth={1.6} /> : <Sun className="size-4" strokeWidth={1.6} />}
        </button>
    );
}

export function AppearanceButton({ onClick }: { onClick: () => void }) {
    return (
        <button type="button" aria-label="Appearance" title="Appearance" onClick={onClick} className={triggerClass}>
            <Palette className="size-4" strokeWidth={1.6} />
        </button>
    );
}
