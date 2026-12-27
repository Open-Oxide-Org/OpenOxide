import type { Completion } from '@codemirror/autocomplete';
import { EditorView } from '@codemirror/view';

export interface SourcedCompletion extends Completion {
    /** Where the name comes from, such as a column's table; shown muted after the label. */
    origin?: string;
}

interface Kind {
    /** Lucide glyph on a 24px grid, drawn by hand because CodeMirror rows are plain DOM. */
    path: string;
    tone: string;
}

// Hues match the object tree's groups.
const FUNCTION: Kind = {
    path: 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2M9 17c2 0 2.8-1 2.8-2.8V10c0-2 1-3.3 3.2-3M9 11.2h5.7',
    tone: 'text-violet-600 dark:text-violet-400',
};
const KEYWORD: Kind = { path: 'm16 18 6-6-6-6M8 6l-6 6 6 6', tone: 'text-muted-foreground' };
const VALUE: Kind = {
    path: 'M8 21s-4-3-4-9 4-9 4-9M16 3s4 3 4 9-4 9-4 9M15 9l-6 6M9 9l6 6',
    tone: 'text-amber-600 dark:text-amber-400',
};

const KINDS: Record<string, Kind> = {
    class: {
        path: 'M3 9h18M9 3v18M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2',
        tone: 'text-sky-600 dark:text-sky-400',
    },
    view: {
        path: 'M2.06 12.35a1 1 0 0 1 0-.7 10.75 10.75 0 0 1 19.88 0 1 1 0 0 1 0 .7 10.75 10.75 0 0 1-19.88 0M15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0',
        tone: 'text-teal-600 dark:text-teal-400',
    },
    property: {
        path: 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2M9 3v18M15 3v18',
        tone: 'text-emerald-600 dark:text-emerald-400',
    },
    namespace: {
        path: 'M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z',
        tone: 'text-muted-foreground',
    },
    type: { path: 'M12 4v16M4 7V5a1 1 0 0 1 1-1h14a1 1 0 0 1 1 1v2M9 20h6', tone: 'text-cyan-700 dark:text-cyan-300' },
    function: FUNCTION,
    keyword: KEYWORD,
    operator: KEYWORD,
    variable: VALUE,
    constant: VALUE,
};

function renderIcon({ type }: Completion) {
    const { path, tone } = KINDS[type ?? ''] ?? KEYWORD;
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('viewBox', '0 0 24 24');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('class', `size-3.5 shrink-0 fill-none stroke-current stroke-2 opacity-80 ${tone}`);
    svg.setAttribute('stroke-linecap', 'round');
    svg.setAttribute('stroke-linejoin', 'round');
    svg.appendChild(document.createElementNS(svg.namespaceURI, 'path')).setAttribute('d', path);
    return svg;
}

function renderOrigin({ origin }: SourcedCompletion) {
    if (!origin) return null;
    const element = document.createElement('span');
    element.className = 'cm-completionOrigin';
    element.textContent = origin;
    return element;
}

export const completionPopupOptions = {
    icons: false,
    // CodeMirror places the label at 50 and the detail at 80.
    addToOptions: [
        { render: renderIcon, position: 20 },
        { render: renderOrigin, position: 60 },
    ],
};

const truncate = { minWidth: '0', overflow: 'hidden', textOverflow: 'ellipsis' };
const surface = {
    border: '1px solid var(--border)',
    borderRadius: 'var(--radius-lg)',
    backgroundColor: 'var(--popover)',
    color: 'var(--popover-foreground)',
    boxShadow: '0 2px 4px -1px rgba(0, 0, 0, 0.05), 0 12px 28px -6px rgba(0, 0, 0, 0.18)',
};

// Selectors repeat CodeMirror's own nesting so they outrank its base theme.
export const completionPopupTheme = EditorView.theme({
    '.cm-tooltip.cm-tooltip-autocomplete': {
        ...surface,
        '& > ul': {
            boxSizing: 'border-box',
            width: 'min(380px, 95vw)',
            minWidth: '0',
            maxHeight: '262px',
            padding: '4px',
            fontFamily: 'var(--font-mono)',
            fontSize: '12px',
        },
        '& > ul > li': {
            display: 'flex',
            alignItems: 'center',
            gap: '8px',
            height: '28px',
            padding: '0 8px',
            borderRadius: 'var(--radius-md)',
            lineHeight: '28px',
        },
        '& > ul > li:hover': { backgroundColor: 'color-mix(in oklab, var(--accent) 50%, transparent)' },
        '& > ul > li[aria-selected]': {
            backgroundColor: 'var(--accent)',
            color: 'var(--accent-foreground)',
        },
    },
    '.cm-tooltip-autocomplete .cm-completionLabel': {
        ...truncate,
        color: 'color-mix(in oklab, var(--popover-foreground) 78%, transparent)',
    },
    '.cm-tooltip-autocomplete .cm-completionMatchedText': {
        color: 'var(--primary)',
        fontWeight: '600',
        textDecoration: 'none',
    },
    '.cm-tooltip-autocomplete .cm-completionOrigin, .cm-tooltip-autocomplete .cm-completionDetail': {
        ...truncate,
        flexShrink: '4',
        marginLeft: '0',
        color: 'var(--muted-foreground)',
        fontSize: '11px',
        fontStyle: 'normal',
        fontVariantNumeric: 'tabular-nums',
    },
    '.cm-tooltip-autocomplete .cm-completionDetail': { marginLeft: 'auto', paddingLeft: '8px' },
    '.cm-tooltip.cm-completionInfo': {
        ...surface,
        margin: '0 4px',
        padding: '6px 10px',
        color: 'var(--muted-foreground)',
        fontSize: '12px',
        lineHeight: '18px',
    },
});
