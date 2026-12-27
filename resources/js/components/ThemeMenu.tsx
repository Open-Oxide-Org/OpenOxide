import { Check, Moon, Palette, Sun } from 'lucide-react';
import { useSyncExternalStore } from 'react';
import { Popover, PopoverContent, PopoverTrigger } from './ui/popover';

type Mode = 'light' | 'dark';
type PaletteOption = { id: string; name: string; accent: string; only?: Mode };

// Accents mirror css/palettes.css; Obsidian has none, so it follows the text color.
const PALETTES: PaletteOption[] = [
    { id: 'default', name: 'Obsidian', accent: 'var(--foreground)' },
    { id: 'charcoal', name: 'Graphite', accent: '#3d6cf0' },
    {
        id: 'cloudflare',
        name: 'Azure',
        accent: 'oklch(0.5772 0.2324 260)',
    },
    { id: 'supabase', name: 'Emerald', accent: '#3ecf8e' },
    { id: 'linear', name: 'Indigo', accent: '#5e6ad2' },
    { id: 'laravel', name: 'Ember', accent: '#f53003' },
    { id: 'raycast', name: 'Coral', accent: '#ff6363' },
];

// Also set on <html> in views/app.html so the first paint matches.
const DEFAULT_PALETTE = PALETTES.find((p) => p.id === 'supabase')!;

const PALETTE_KEY = 'theme-palette';
const MODE_KEY = 'theme-mode';

function read(key: string) {
    try {
        return window.localStorage.getItem(key);
    } catch {
        return null;
    }
}

function write(key: string, value: string) {
    try {
        window.localStorage.setItem(key, value);
    } catch {
        // Storage blocked: the choice just won't survive a reload.
    }
}

const server = typeof window === 'undefined';
function resolveInitialPalette(): PaletteOption {
    if (server) return DEFAULT_PALETTE;
    const stored = read(PALETTE_KEY);
    const matched = stored ? PALETTES.find((p) => p.id === stored) : undefined;
    if (stored && !matched) write(PALETTE_KEY, DEFAULT_PALETTE.id);
    return matched ?? DEFAULT_PALETTE;
}

let theme = {
    palette: resolveInitialPalette(),
    mode: (!server && read(MODE_KEY) === 'light' ? 'light' : 'dark') as Mode,
};
const serverTheme = theme;
const listeners = new Set<() => void>();

// A single-mode palette overrides the preference without overwriting it.
const effectiveMode = ({ palette, mode }: typeof theme) => palette.only ?? mode;

function apply() {
    const root = document.documentElement;
    if (theme.palette.id === 'default') delete root.dataset.palette;
    else root.dataset.palette = theme.palette.id;
    root.classList.toggle('dark', effectiveMode(theme) === 'dark');
}

// Applied at import so a reload doesn't flash the wrong theme.
if (!server) apply();

function update(change: Partial<typeof theme>) {
    theme = { ...theme, ...change };
    apply();
    listeners.forEach((listener) => listener());
}

function subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
        listeners.delete(listener);
    };
}

const useTheme = () =>
    useSyncExternalStore(
        subscribe,
        () => theme,
        () => serverTheme,
    );

export const useDarkMode = () => effectiveMode(useTheme()) === 'dark';

const triggerClass =
    'flex size-8 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors outline-none hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40';

export function ModeToggle() {
    const current = useTheme();
    const mode = effectiveMode(current);
    const { only, name } = current.palette;
    const next: Mode = mode === 'dark' ? 'light' : 'dark';
    const label = only ? `${name} is ${only} only` : `Switch to ${next} mode`;

    return (
        <button
            type="button"
            aria-label={label}
            title={label}
            disabled={only !== undefined}
            onClick={() => {
                update({ mode: next });
                write(MODE_KEY, next);
            }}
            className={`${triggerClass} disabled:cursor-not-allowed disabled:opacity-40`}
        >
            {mode === 'dark' ? (
                <Moon className="size-4" strokeWidth={1.6} />
            ) : (
                <Sun className="size-4" strokeWidth={1.6} />
            )}
        </button>
    );
}

export function PaletteMenu() {
    const current = useTheme();

    return (
        <Popover>
            <PopoverTrigger
                aria-label="Theme"
                title="Theme"
                className={`${triggerClass} aria-expanded:bg-accent aria-expanded:text-foreground`}
            >
                <Palette className="size-4" strokeWidth={1.6} />
            </PopoverTrigger>
            <PopoverContent align="end" sideOffset={6} className="w-48 gap-0 p-1">
                {PALETTES.map((palette) => (
                    <button
                        key={palette.id}
                        type="button"
                        aria-pressed={palette === current.palette}
                        onClick={() => {
                            update({ palette });
                            write(PALETTE_KEY, palette.id);
                        }}
                        className="flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-[13px] outline-none transition-colors hover:bg-accent/70 focus-visible:bg-accent/70"
                    >
                        <span className="size-3 shrink-0 rounded-full" style={{ backgroundColor: palette.accent }} />
                        <span className="flex-1 truncate text-left">{palette.name}</span>
                        {palette.only && (
                            <span className="shrink-0 text-[11px] text-muted-foreground">
                                {palette.only === 'dark' ? 'Dark only' : 'Light only'}
                            </span>
                        )}
                        {palette === current.palette && (
                            <Check className="size-3.5 text-muted-foreground" strokeWidth={2} />
                        )}
                    </button>
                ))}
            </PopoverContent>
        </Popover>
    );
}
