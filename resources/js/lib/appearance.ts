import { useSyncExternalStore } from 'react';

// Accents mirror css/palettes.css; Obsidian has none, so it shows as black and white.
export const PALETTES = [
    { id: 'supabase', name: 'Emerald', accent: '#3ecf8e' },
    { id: 'default', name: 'Obsidian', accent: 'linear-gradient(135deg, #0b0b0c 50%, #ffffff 50%)' },
    { id: 'charcoal', name: 'Graphite', accent: '#3d6cf0' },
    { id: 'cloudflare', name: 'Azure', accent: 'oklch(0.5772 0.2324 260)' },
    { id: 'linear', name: 'Indigo', accent: '#5e6ad2' },
    { id: 'laravel', name: 'Ember', accent: '#f53003' },
    { id: 'raycast', name: 'Coral', accent: '#ff6363' },
] as const;

export const MODES = [
    { id: 'light', name: 'Light' },
    { id: 'dark', name: 'Dark' },
    { id: 'system', name: 'System' },
] as const;

export const FONTS = [
    { id: 'system', name: 'System', family: 'ui-sans-serif, system-ui, sans-serif' },
    { id: 'inter', name: 'Inter', family: "'Inter', system-ui, sans-serif" },
    { id: 'geist', name: 'Geist', family: "'Geist', system-ui, sans-serif" },
    { id: 'plex', name: 'IBM Plex Sans', family: "'IBM Plex Sans', system-ui, sans-serif" },
    { id: 'dm-sans', name: 'DM Sans', family: "'DM Sans', system-ui, sans-serif" },
] as const;

export const HEADING_FONTS = [{ id: 'match', name: 'Same as font', family: undefined }, ...FONTS] as const;

export const RADII = [
    { id: 'none', name: 'None' },
    { id: 'sm', name: 'SM' },
    { id: 'md', name: 'MD' },
    { id: 'lg', name: 'LG' },
    { id: 'xl', name: 'XL' },
] as const;

export const CONTENTS = [
    { id: 'full', name: 'Full' },
    { id: 'centered', name: 'Centered' },
] as const;

const CHOICES = {
    palette: PALETTES,
    mode: MODES,
    font: FONTS,
    heading: HEADING_FONTS,
    radius: RADII,
    content: CONTENTS,
};

export type Appearance = { [K in keyof typeof CHOICES]: (typeof CHOICES)[K][number]['id'] };

// Palette and mode are also set on <html> in views/app.html so the first paint matches.
export const DEFAULT_APPEARANCE: Appearance = {
    palette: 'supabase',
    mode: 'dark',
    font: 'system',
    heading: 'match',
    radius: 'md',
    content: 'full',
};

const KEYS = Object.keys(DEFAULT_APPEARANCE) as (keyof Appearance)[];

/** Only the choices that differ from the default, which is what gets stored and set on <html>. */
export function changedChoices(appearance: Appearance): Partial<Appearance> {
    return Object.fromEntries(
        KEYS.filter((key) => appearance[key] !== DEFAULT_APPEARANCE[key]).map((key) => [key, appearance[key]]),
    );
}

/** Reads each choice, falling back to the default for anything missing or no longer offered. */
export function readAppearance(read: (key: string) => string | null): Appearance {
    const known = KEYS.map((key) => [key, read(`theme-${key}`)] as const).filter(([key, stored]) =>
        CHOICES[key].some(({ id }) => id === stored),
    );
    return { ...DEFAULT_APPEARANCE, ...(Object.fromEntries(known) as Partial<Appearance>) };
}

const pick = <T>(options: readonly T[]) => options[Math.floor(Math.random() * options.length)];

/** A new palette every time; mode and fonts stay, as those are about reading comfort. */
export function randomLook(current: Appearance): Partial<Appearance> {
    return {
        palette: pick(PALETTES.filter(({ id }) => id !== current.palette)).id,
        radius: pick(RADII).id,
        content: pick(CONTENTS).id,
    };
}

const server = typeof window === 'undefined';
const prefersDark = server ? null : window.matchMedia('(prefers-color-scheme: dark)');

const isDark = ({ mode }: Appearance) => (mode === 'system' ? (prefersDark?.matches ?? true) : mode === 'dark');

function readStored(key: string) {
    try {
        return window.localStorage.getItem(key);
    } catch {
        return null;
    }
}

let appearance = server ? DEFAULT_APPEARANCE : readAppearance(readStored);
const listeners = new Set<() => void>();

function apply() {
    const root = document.documentElement;
    const { palette, mode: _mode, ...rest } = appearance;
    const changed = changedChoices(appearance);
    if (palette === 'default') delete root.dataset.palette;
    else root.dataset.palette = palette;
    root.classList.toggle('dark', isDark(appearance));
    for (const key of Object.keys(rest) as (keyof typeof rest)[]) {
        const value = changed[key];
        if (value) root.dataset[key] = value;
        else delete root.dataset[key];
    }
}

function store() {
    const changed = changedChoices(appearance);
    try {
        for (const key of KEYS) {
            const value = changed[key];
            if (value) window.localStorage.setItem(`theme-${key}`, value);
            else window.localStorage.removeItem(`theme-${key}`);
        }
    } catch {
        // Storage blocked: the choice just won't survive a reload.
    }
}

export function setAppearance(change: Partial<Appearance>) {
    appearance = { ...appearance, ...change };
    store();
    apply();
    listeners.forEach((listener) => listener());
}

if (!server) {
    // Applied at import so a reload doesn't flash the wrong theme.
    apply();
    prefersDark?.addEventListener('change', () => {
        if (appearance.mode === 'system') setAppearance({});
    });
}

function subscribe(listener: () => void) {
    listeners.add(listener);
    return () => {
        listeners.delete(listener);
    };
}

export const useAppearance = () =>
    useSyncExternalStore(
        subscribe,
        () => appearance,
        () => DEFAULT_APPEARANCE,
    );

export const useDarkMode = () => isDark(useAppearance());
