import type { CSSProperties } from 'react';

export const NODE_SHADOW =
    'shadow-[0_1px_2px_rgb(0_0_0/0.05),0_4px_12px_rgb(0_0_0/0.08)] dark:shadow-[0_2px_12px_rgb(0_0_0/0.4)]';

export const CANVAS_CLS =
    'bg-[color-mix(in_srgb,var(--foreground)_3.5%,var(--background))] [&_.react-flow__controls]:overflow-hidden [&_.react-flow__controls]:rounded-lg';

export const CANVAS_VARS = {
    '--xy-controls-button-background-color': 'var(--card)',
    '--xy-controls-button-background-color-hover': 'var(--accent)',
    '--xy-controls-button-color': 'var(--muted-foreground)',
    '--xy-controls-button-color-hover': 'var(--foreground)',
    '--xy-controls-button-border-color': 'var(--border)',
    '--xy-background-pattern-color': 'color-mix(in srgb, var(--foreground) 18%, transparent)',
} as CSSProperties;
