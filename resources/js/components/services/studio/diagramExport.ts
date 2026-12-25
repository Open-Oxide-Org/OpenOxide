/** Draws the diagram as plain SVG shapes (no foreignObject), so any vector editor can open it. */
import { Fingerprint, KeyRound, Link2 } from 'lucide-react';
import { createElement } from 'react';
import { flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import type { SchemaGraph } from '../../../lib/studioDiagram';
import {
    BODY_PADDING,
    CHARACTER,
    type DiagramPrefs,
    DIVIDER_GAP,
    dividerRow,
    HEADER_HEIGHT,
    ICON_SLOT,
    indexLabel,
    type KeyRole,
    keyRoles,
    JUMP_SLOT,
    NULL_SLOT,
    RING,
    type Rect,
    relationRoutes,
    ROW_HEIGHT,
    ROW_LEFT,
    ROW_RIGHT,
    SECOND_ICON,
    shortType,
    shownColumns,
    shownIndexes,
    tableNote,
    tableSummary,
    TYPE_CHARACTER,
    TYPE_GAP,
} from './diagramLayout';
import { TYPE_TOKENS, typeFamily, typeParts } from './diagramTypeColor';

const TOKENS = [
    'erd-canvas',
    'erd-card',
    'erd-header',
    'erd-pk',
    'erd-sheen',
    'erd-wire',
    'foreground',
    'muted-foreground',
    'info',
    ...TYPE_TOKENS,
] as const;

type Palette = Record<(typeof TOKENS)[number], string>;

/** The diagram's colours as they are now, flattened to rgba for editors that do not read oklch. */
function palette(within: Element) {
    const probe = within.appendChild(document.createElement('span'));
    // The wire's colour is mixed on the wire itself.
    probe.className = 'erd-wire';
    const context = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;
    const flat = (color: string) => {
        probe.style.color = color;
        context.clearRect(0, 0, 1, 1);
        context.fillStyle = getComputedStyle(probe).color;
        context.fillRect(0, 0, 1, 1);
        const [r, g, b, a] = context.getImageData(0, 0, 1, 1).data;
        return `rgba(${r},${g},${b},${+(a / 255).toFixed(3)})`;
    };
    const color = Object.fromEntries(TOKENS.map((token) => [token, flat(`var(--${token})`)])) as Palette;
    probe.remove();
    return color;
}

const escape = (value: string) =>
    value
        // Control characters are not allowed in XML at all.
        // oxlint-disable-next-line no-control-regex
        .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g, '')
        .replaceAll('&', '&amp;')
        .replaceAll('<', '&lt;')
        .replaceAll('>', '&gt;')
        .replaceAll('"', '&quot;');

const KEY_ICONS: Record<KeyRole, { Icon: typeof KeyRound; token: keyof Palette }> = {
    primary: { Icon: KeyRound, token: 'erd-pk' },
    foreign: { Icon: Link2, token: 'info' },
    unique: { Icon: Fingerprint, token: 'muted-foreground' },
};

/** The same icons as the canvas, as SVG markup to nest in the image. */
function iconMarkup() {
    const host = document.createElement('div');
    const root = createRoot(host);
    const markup = (role: KeyRole) => {
        flushSync(() => root.render(createElement(KEY_ICONS[role].Icon)));
        return host.innerHTML;
    };
    const icons = { primary: markup('primary'), foreign: markup('foreign'), unique: markup('unique') };
    root.unmount();
    return icons;
}

const clip = (value: string, width: number, advance = CHARACTER) => {
    const room = Math.max(1, Math.floor(width / advance));
    return value.length > room ? `${value.slice(0, room - 1)}…` : value;
};

export function diagramSvg(graph: SchemaGraph, rects: Map<string, Rect>, prefs: DiagramPrefs, theme: Element) {
    const color = palette(theme);
    const tables = new Map(graph.tables.map((table) => [table.id, table]));
    const routes = relationRoutes(graph, rects, prefs);
    // Lines may run outside the outermost cards.
    const corners = [
        ...[...rects.values()].flatMap((rect) => [rect, { x: rect.x + rect.width, y: rect.y + rect.height }]),
        ...[...routes.values()].flatMap((route) => route.points),
    ];
    const margin = 48;
    const left = Math.min(...corners.map((point) => point.x)) - margin;
    const top = Math.min(...corners.map((point) => point.y)) - margin;
    const width = Math.ceil(Math.max(...corners.map((point) => point.x)) + margin - left);
    const height = Math.ceil(Math.max(...corners.map((point) => point.y)) + margin - top);
    const mono = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';
    const sans = 'ui-sans-serif, system-ui, sans-serif';
    const icons = iconMarkup();
    const icon = (role: KeyRole, x: number, y: number, size: number) => {
        const tint = color[KEY_ICONS[role].token];
        const placed = icons[role]
            .replace(/ (width|height)="24"/g, '')
            .replace('<svg', `<svg x="${x}" y="${y}" width="${size}" height="${size}"`);
        return `<g color="${tint}">${placed}</g>`;
    };
    const rule = (x: number, y: number, length: number, opacity: number) =>
        `<path d="M${x} ${y}h${length}" stroke="${color.foreground}" stroke-opacity="${opacity}"/>`;
    const text = (
        x: number,
        y: number,
        value: string,
        { fill = color.foreground, size = 11, weight = 400, anchor = 'start', opacity = 1, family = mono } = {},
    ) =>
        `<text x="${x}" y="${y}" fill="${fill}" fill-opacity="${opacity}" font-family="${family}" font-size="${size}" font-weight="${weight}" text-anchor="${anchor}">${escape(value)}</text>`;

    /** One right-aligned run of differently coloured pieces. */
    const spans = (x: number, y: number, pieces: [string, string][]) =>
        `<text x="${x}" y="${y}" font-family="${mono}" font-size="11" text-anchor="end">` +
        pieces.map(([value, fill]) => `<tspan fill="${fill}">${escape(value)}</tspan>`).join('') +
        '</text>';

    const edges = graph.relations.flatMap((relation) => {
        const route = routes.get(relation.id);
        if (!route) return [];
        const rings = route.rings
            .map(({ x, y }) => `<circle cx="${x}" cy="${y}" r="${RING}" fill="${color['erd-canvas']}"/>`)
            .join('');
        return [
            `<g fill="none" stroke="${color['erd-wire']}" stroke-width="1.75" stroke-linecap="round">` +
                `<path d="${route.line}"${relation.required ? '' : ' stroke-dasharray="3 5"'}/>` +
                `<path d="${route.stems}${route.ends}"/>${rings}</g>`,
        ];
    });

    const nodes = [...rects].map(([id, rect]) => {
        const table = tables.get(id)!;
        const { x, y } = rect;
        const summary = tableSummary(table);
        const parts = [
            `<rect x="${x}" y="${y}" width="${rect.width}" height="${rect.height}" rx="8" fill="${color['erd-card']}"/>`,
            `<path d="M${x} ${y + HEADER_HEIGHT}V${y + 8}a8 8 0 0 1 8-8H${x + rect.width - 8}a8 8 0 0 1 8 8V${y + HEADER_HEIGHT}Z" fill="${color['erd-header']}"/>`,
            rule(x, y + HEADER_HEIGHT + 0.5, rect.width, 0.12),
            `<rect x="${x + 0.5}" y="${y + 0.5}" width="${rect.width - 1}" height="${rect.height - 1}" rx="7.5" fill="none" stroke="${color.foreground}" stroke-opacity="0.2"${table.external ? ' stroke-dasharray="4 3"' : ''}/>`,
            `<path d="M${x + 8} ${y + 1.5}H${x + rect.width - 8}" stroke="${color['erd-sheen']}"/>`,
            text(x + 11, y + 23, clip(table.name, rect.width - summary.length * 6.2 - 30, 7.6), {
                size: 13.5,
                weight: 600,
                family: sans,
            }),
            text(x + rect.width - 11, y + 23, summary, {
                fill: color['muted-foreground'],
                anchor: 'end',
                family: sans,
            }),
        ];
        // Inside the border, as on the canvas.
        let line = y + 1 + HEADER_HEIGHT + BODY_PADDING;
        const baseline = ROW_HEIGHT / 2 + 4;
        const muted = (value: string) => {
            parts.push(
                text(x + 11, line + baseline, clip(value, rect.width - 22, 6), {
                    fill: color['muted-foreground'],
                    size: 10,
                }),
            );
            line += ROW_HEIGHT;
        };
        const note = tableNote(table);
        if (note) muted(note);
        const columns = shownColumns(table, prefs.columns);
        const divider = dividerRow(columns);
        columns.forEach((column, row) => {
            if (row === divider) {
                parts.push(rule(x + 1, line + DIVIDER_GAP / 2, rect.width - 2, 0.12));
                line += DIVIDER_GAP;
            }
            const roles = prefs.keys ? keyRoles(column) : [];
            const start = x + 1 + ROW_LEFT + (prefs.keys ? ICON_SLOT : 0);
            // Where types end; the nullable mark has its own slot after it.
            const end = x + rect.width - 1 - ROW_RIGHT - NULL_SLOT;
            const type = prefs.types ? clip(shortType(column.type), 128, TYPE_CHARACTER) : '';
            const second = roles.length > 1 ? SECOND_ICON : 0;
            const jump = column.foreign ? JUMP_SLOT : 0;
            const name = clip(column.name, end - start - second - jump - type.length * TYPE_CHARACTER - TYPE_GAP);
            if (roles[0]) parts.push(icon(roles[0], x + 1 + ROW_LEFT, line + (ROW_HEIGHT - 13) / 2, 13));
            parts.push(
                text(start, line + baseline, name, {
                    size: 12,
                    weight: column.primary ? 600 : 400,
                    opacity: column.primary || column.foreign ? 1 : 0.8,
                }),
            );
            if (column.foreign) {
                // The link dot, at the end of the name's room as on the canvas.
                const dot = end - type.length * TYPE_CHARACTER - TYPE_GAP - 6;
                parts.push(
                    `<circle cx="${dot}" cy="${line + ROW_HEIGHT / 2}" r="2" fill="${color.info}" fill-opacity="0.7"/>`,
                );
            }
            if (roles[1]) parts.push(icon(roles[1], start + name.length * 7.2 + 4, line + (ROW_HEIGHT - 10) / 2, 10));
            if (type) {
                const pieces = typeParts(type, typeFamily(column.type)).map((part): [string, string] => [
                    part.text,
                    color[part.token],
                ]);
                parts.push(spans(end, line + baseline, pieces));
            }
            if (prefs.nullability && column.nullable) {
                parts.push(
                    text(end + NULL_SLOT, line + baseline, '?', { fill: color['erd-type-punctuation'], anchor: 'end' }),
                );
            }
            line += ROW_HEIGHT;
        });
        for (const index of shownIndexes(table, prefs)) muted(indexLabel(index));
        return parts.join('');
    });

    return {
        width,
        height,
        markup:
            `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="${left} ${top} ${width} ${height}">` +
            `<rect x="${left}" y="${top}" width="${width}" height="${height}" fill="${color['erd-canvas']}"/>` +
            `${edges.join('')}${nodes.join('')}</svg>`,
    };
}

function save(name: string, blob: Blob) {
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = name;
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/** Browsers refuse canvases much past this. */
const MAX_SIDE = 8192;
const MAX_AREA = 32_000_000;

export async function exportDiagram(
    format: 'svg' | 'png',
    name: string,
    graph: SchemaGraph,
    rects: Map<string, Rect>,
    prefs: DiagramPrefs,
    theme: Element,
) {
    const { markup, width, height } = diagramSvg(graph, rects, prefs, theme);
    const svg = new Blob([markup], { type: 'image/svg+xml;charset=utf-8' });
    if (format === 'svg') return save(`${name}.svg`, svg);
    const url = URL.createObjectURL(svg);
    try {
        const image = new Image();
        image.src = url;
        await image.decode();
        const scale = Math.min(2, MAX_SIDE / width, MAX_SIDE / height, Math.sqrt(MAX_AREA / (width * height)));
        const canvas = document.createElement('canvas');
        canvas.width = Math.floor(width * scale);
        canvas.height = Math.floor(height * scale);
        canvas.getContext('2d')!.drawImage(image, 0, 0, canvas.width, canvas.height);
        const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, 'image/png'));
        if (!png) throw new Error('The diagram is too large for a PNG. Export it as SVG.');
        save(`${name}.png`, png);
    } finally {
        URL.revokeObjectURL(url);
    }
}
