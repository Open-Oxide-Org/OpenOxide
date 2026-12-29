/** What both renderers draw: the text and icons of a card, and the state that changes from frame to frame. */
import type { Camera } from './camera';
import type { Store } from './store';
import type { Theme } from './theme';
import { HEADER_HEIGHT, type KeyRole } from '../diagramLayout';
import { typeFamily, typeParts } from '../diagramTypeColor';

/** Width of one character of monospace text, per unit of its size. */
export const ADVANCE = 0.602;

export const Face = { Mono: 0, Bold: 1, Title: 2 } as const;
export type Face = (typeof Face)[keyof typeof Face];

/** The type inks follow in the order of `Theme.types`. */
export const Ink = { Text: 0, Soft: 1, Muted: 2, Pk: 3, Fk: 4, Types: 5 } as const;

export const inkColors = (theme: Theme) => [theme.text, theme.soft, theme.muted, theme.pk, theme.fk, ...theme.types];

const TYPE_INKS: Record<string, number> = Object.fromEntries(
    ['string', 'number', 'boolean', 'temporal', 'structured', 'punctuation', 'parameter'].map((family, at) => [
        `erd-type-${family}`,
        Ink.Types + at,
    ]),
);

/** Private-use characters that are drawn as the icons React Flow's cards use. */
const ICONS: Record<KeyRole, string> = { primary: '\uE000', foreign: '\uE001', unique: '\uE002' };

/** Lucide's key-round, link-2 and fingerprint, in their 24 unit box. */
const ICON_PATHS: Record<string, string> = {
    [ICONS.primary]:
        'M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z M16.5 7.5h.01',
    [ICONS.foreign]: 'M9 17H7A5 5 0 0 1 7 7h2 M15 7h2a5 5 0 1 1 0 10h-2 M8 12h8',
    [ICONS.unique]:
        'M12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4 M14 13.12c0 2.38 0 6.38-1 8.88 M17.29 21.02c.12-.6.43-2.3.5-3.02 M2 12a10 10 0 0 1 18-6 M2 16h.01 M21.8 16c.2-2 .131-5.354 0-6 M5 19.5C5.5 18 6 15 6 12a6 6 0 0 1 .34-2 M8.65 22c.21-.66.45-1.32.57-2 M9 6.8a6 6 0 0 1 9 5.2v2',
};

const paths = new Map<string, Path2D>();
const iconPath = (icon: string) => {
    let path = paths.get(icon);
    if (!path) paths.set(icon, (path = new Path2D(icon)));
    return path;
};

export const fontOf = (theme: Theme, face: Face, size: number) =>
    face === Face.Title ? `600 ${size}px ${theme.sans}` : `${face === Face.Bold ? 600 : 400} ${size}px ${theme.mono}`;

export const isIcon = (character: string) => character in ICON_PATHS;

/** Text of one face, or one icon, with its left edge at `x` and its middle at `y`, in the current colour. */
export function paintGlyph(
    context: CanvasRenderingContext2D,
    character: string,
    x: number,
    y: number,
    size: number,
    face: Face,
    theme: Theme,
) {
    const icon = ICON_PATHS[character];
    if (!icon) {
        context.font = fontOf(theme, face, size);
        context.textBaseline = 'middle';
        context.fillText(character, x, y);
        return;
    }
    context.save();
    context.translate(x, y - size / 2);
    context.scale(size / 24, size / 24);
    context.strokeStyle = context.fillStyle;
    context.lineWidth = 2;
    context.lineCap = 'round';
    context.lineJoin = 'round';
    context.stroke(iconPath(icon));
    context.restore();
}

/** How far each character moves the pen, per unit of size. */
export type Advance = (character: string, face: Face) => number;

export function createAdvance(theme: Theme): Advance {
    const context = document.createElement('canvas').getContext('2d');
    const widths = new Map<string, number>();
    return (character, face) => {
        if (face !== Face.Title || !context) return ADVANCE;
        let width = widths.get(character);
        if (width === undefined) {
            context.font = fontOf(theme, face, 100);
            width = context.measureText(character).width / 100;
            widths.set(character, width);
        }
        return width;
    };
}

/** `x` is the left edge and `y` the middle, in diagram units. */
export type Emit = (text: string, x: number, y: number, size: number, ink: number, face: Face) => void;

export function textWidth(text: string, size: number, face: Face, advance: Advance) {
    let width = 0;
    for (const character of text) width += advance(character, face);
    return width * size;
}

const clip = (text: string, room: number, size: number, face: Face, advance: Advance) => {
    if (textWidth(text, size, face, advance) <= room) return text;
    let width = advance('…', face) * size;
    let kept = '';
    for (const character of text) {
        width += advance(character, face) * size;
        if (width > room) break;
        kept += character;
    }
    return kept ? `${kept}…` : '';
};

/** The size a title has at rest, as on the React Flow card. */
export const TITLE = 13.5;
/** From this zoom on, titles stay at that size. */
export const TITLE_HELD = 11 / TITLE;

/** The name in the header with its column and row counts, or filling the card while columns are unreadable. */
export function titleText(store: Store, i: number, zoom: number, centred: boolean, emit: Emit, advance: Advance) {
    const name = store.names[i];
    const [x, y, w, h] = [store.X[i], store.Y[i], store.W[i], store.H[i]];
    const most = Math.min(h * 0.6, (w - 20) / textWidth(name, 1, Face.Title, advance));
    // Held near 11px on screen while zoomed out, as far as the card allows.
    const size =
        zoom >= TITLE_HELD
            ? TITLE
            : Math.max(1, Math.floor(Math.min(Math.max(11 / zoom, TITLE), Math.max(most, centred ? 0 : TITLE))));
    const summary = centred ? '' : store.cards[i].summary;
    const aside = textWidth(summary, 11, Face.Mono, advance);
    const shown = clip(name, w - 20 - (aside ? aside + 8 : 0), size, Face.Title, advance);
    const left = x + (centred ? (w - textWidth(shown, size, Face.Title, advance)) / 2 : 10);
    emit(shown, left, y + (centred ? h : HEADER_HEIGHT) / 2, size, Ink.Text, Face.Title);
    if (summary) emit(summary, x + w - 10 - aside, y + HEADER_HEIGHT / 2, 11, Ink.Muted, Face.Mono);
}

export function bodyText(store: Store, i: number, emit: Emit, advance: Advance) {
    const { rows, notes } = store.cards[i];
    const [x, y, w] = [store.X[i], store.Y[i], store.W[i]];
    const roleInk = { primary: Ink.Pk, foreign: Ink.Fk, unique: Ink.Muted } as const;
    for (const row of rows) {
        const at = y + row.at;
        const [first, second] = row.roles;
        const left = row.keys ? 30 : 10;
        if (first) emit(ICONS[first], x + 10, at, 12, roleInk[first], Face.Mono);

        const type = clip(row.type, w * 0.45, 11, Face.Mono, advance);
        const typeLeft = x + w - 15 - textWidth(type, 11, Face.Mono, advance);
        let column = typeLeft;
        for (const part of typeParts(type, typeFamily(row.fullType))) {
            const ink = TYPE_INKS[part.token] ?? Ink.Muted;
            emit(part.text, column, at, 11, ink, Face.Mono);
            column += textWidth(part.text, 11, Face.Mono, advance);
        }
        if (row.nullable) emit('?', x + w - 14, at, 11, TYPE_INKS['erd-type-punctuation'], Face.Mono);
        if (row.foreign) emit('→', typeLeft - 14, at, 12, Ink.Fk, Face.Mono);

        const face = row.primary ? Face.Bold : Face.Mono;
        const room = typeLeft - x - left - (row.foreign ? 20 : 8) - (second ? 14 : 0);
        const name = clip(row.name, room, 12, face, advance);
        emit(name, x + left, at, 12, row.primary || row.foreign ? Ink.Text : Ink.Soft, face);
        if (second) {
            emit(ICONS[second], x + left + textWidth(name, 12, face, advance) + 4, at, 10, roleInk[second], Face.Mono);
        }
    }
    for (const note of notes) {
        emit(clip(note.text, w - 20, 11, Face.Mono, advance), x + 10, y + note.at, 11, Ink.Muted, Face.Mono);
    }
}

export interface Scene {
    store: Store;
    theme: Theme;
    /** Tables that stand out, and whether everything else fades for them. */
    focus: Set<number>;
    near: Set<number>;
    wires: Set<number>;
    dimTables: boolean;
    dimWires: boolean;
}

export interface Renderer {
    kind: 'webgl2' | 'canvas2d';
    /** Draws a frame; true asks for another, for text that did not fit this one's budget. */
    draw(scene: Scene, camera: Camera, dpr: number, settled: boolean): boolean;
    /** A dragged table and its lines have new places. */
    moved(scene: Scene, table: number): void;
    /** What stands out changed. */
    emphasis(scene: Scene): void;
    dispose(): void;
}
