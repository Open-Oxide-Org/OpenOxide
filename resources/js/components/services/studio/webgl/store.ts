/** The diagram as flat typed arrays: everything the renderers draw from, and can rebuild the GPU from. */
import type { DiagramTable, SchemaGraph } from '../../../../lib/studioDiagram';
import {
    BODY_PADDING,
    DIVIDER_GAP,
    type DiagramPrefs,
    dividerRow,
    draftRoute,
    draftRows,
    HEADER_HEIGHT,
    indexLabel,
    type Rect,
    type KeyRole,
    keyRoles,
    type Route,
    ROW_HEIGHT,
    shortType,
    shownColumns,
    shownIndexes,
    tableNote,
    tableSummary,
} from '../diagramLayout';
import { RADIUS } from '../diagramRouting';
import { buildGrid, extent, type Grid, hitBox } from './spatial';

/** Cells of the hit-test grid, and of the coarser one that orders tables for culling and text. */
const HIT_CELL = 512;
export const CHUNK = 2048;
/** x1, y1, x2, y2 of one straight piece of a relation's line. */
export const SEGMENT = 4;
/** Room every relation has in the segment array, so a dragged one always fits back. */
const MIN_SLOTS = 16;

export interface CardRow {
    /** The row's middle, down from the card's top. */
    at: number;
    name: string;
    /** As shown, and whole, which decides its colour. */
    type: string;
    fullType: string;
    nullable: boolean;
    primary: boolean;
    foreign: boolean;
    /** The icons to show, and whether there is an icon column. */
    roles: KeyRole[];
    keys: boolean;
}

export interface CardText {
    /** Column and row counts, beside the name. */
    summary: string;
    rows: CardRow[];
    /** Muted single lines: the note above the columns and the indexes below. */
    notes: { at: number; text: string }[];
    /** Where the line between keys and other columns sits, or 0. */
    divider: number;
}

export function cardText(table: DiagramTable, prefs: DiagramPrefs): CardText {
    const columns = shownColumns(table, prefs.columns);
    const split = dividerRow(columns);
    const notes: CardText['notes'] = [];
    let top = HEADER_HEIGHT + BODY_PADDING + 1;
    let divider = 0;
    const note = tableNote(table);
    if (note) {
        notes.push({ at: top + ROW_HEIGHT / 2, text: note });
        top += ROW_HEIGHT;
    }
    const rows = columns.map((column, index): CardRow => {
        if (index === split) {
            divider = top + DIVIDER_GAP / 2;
            top += DIVIDER_GAP;
        }
        const at = top + ROW_HEIGHT / 2;
        top += ROW_HEIGHT;
        return {
            at,
            name: column.name,
            type: prefs.types ? shortType(column.type) : '',
            fullType: column.type,
            nullable: prefs.nullability && column.nullable,
            primary: column.primary,
            foreign: column.foreign,
            roles: prefs.keys ? keyRoles(column) : [],
            keys: prefs.keys,
        };
    });
    for (const index of shownIndexes(table, prefs)) {
        notes.push({ at: top + ROW_HEIGHT / 2, text: indexLabel(index) });
        top += ROW_HEIGHT;
    }
    return { summary: tableSummary(table), rows, notes, divider };
}

/** Names that group tables: the schema where there are several, otherwise the first word of the name. */
export function groupNames(tables: DiagramTable[]) {
    const schemas = new Set(tables.map((table) => table.schema));
    if (schemas.size > 1) return tables.map((table) => table.schema ?? '');
    const words = tables.map((table) => table.name.split(/[_-]|(?<=[a-z0-9])(?=[A-Z])/));
    const firsts = new Map<string, number>();
    for (const [first] of words) firsts.set(first, (firsts.get(first) ?? 0) + 1);
    // One word on most of a large schema tells nothing apart, so its tables go by two.
    return words.map(([first, second]) =>
        second && tables.length > 20 && firsts.get(first)! > tables.length / 2 ? `${first}_${second}` : first,
    );
}

export interface GroupLabel {
    x: number;
    y: number;
    text: string;
}

export interface Store {
    n: number;
    ids: string[];
    index: Map<string, number>;
    names: string[];
    tables: DiagramTable[];
    cards: CardText[];
    X: Float32Array;
    Y: Float32Array;
    W: Float32Array;
    H: Float32Array;
    /** Which accent colour a table's group takes. */
    group: Uint8Array;
    relationIds: string[];
    relationIndex: Map<string, number>;
    from: Uint32Array;
    to: Uint32Array;
    /** Per relation, how far down its card each end leaves. */
    rows: Route['rows'][];
    /** Relation `e` owns segments `segmentStart[e]..segmentStart[e + 1]`; unused ones have no length. */
    segments: Float32Array;
    /** Per segment, whether it is dashed: the line of an optional relation, but not its marks. */
    dashes: Uint8Array;
    segmentStart: Uint32Array;
    /** Relations of table `i` are `adjacent[adjacentStart[i]..adjacentStart[i + 1]]`. */
    adjacentStart: Uint32Array;
    adjacent: Uint32Array;
    graph: SchemaGraph;
    grid: Grid;
    chunks: Grid;
    /** Tables dragged since the grids were built. */
    moved: Set<number>;
    labels: GroupLabel[];
}

const rectAt = (store: Store, i: number): Rect => ({
    x: store.X[i],
    y: store.Y[i],
    width: store.W[i],
    height: store.H[i],
});

/**
 * The straight pieces of a route: its line, with corners rounded, then the crow's foot or bar at each end.
 * The first `lines` of them are the line.
 */
export function routeSegments({ points, stems, ends }: Pick<Route, 'points' | 'stems' | 'ends'>) {
    const out: number[] = [];
    let cursor: [number, number] = [points[0].x, points[0].y];
    const to = (x: number, y: number) => {
        if (x !== cursor[0] || y !== cursor[1]) out.push(cursor[0], cursor[1], x, y);
        cursor = [x, y];
    };
    for (let k = 1; k < points.length - 1; k++) {
        const [a, corner, b] = [points[k - 1], points[k], points[k + 1]];
        const before = Math.hypot(corner.x - a.x, corner.y - a.y);
        const after = Math.hypot(b.x - corner.x, b.y - corner.y);
        const radius = Math.min(RADIUS, before / 2, after / 2);
        if (!radius) continue;
        const [fromX, fromY] = [
            corner.x + ((a.x - corner.x) / before) * radius,
            corner.y + ((a.y - corner.y) / before) * radius,
        ];
        const [toX, toY] = [
            corner.x + ((b.x - corner.x) / after) * radius,
            corner.y + ((b.y - corner.y) / after) * radius,
        ];
        to(fromX, fromY);
        for (const t of [1 / 3, 2 / 3, 1]) {
            const u = 1 - t;
            to(u * u * fromX + 2 * u * t * corner.x + t * t * toX, u * u * fromY + 2 * u * t * corner.y + t * t * toY);
        }
    }
    const last = points[points.length - 1];
    to(last.x, last.y);
    const lines = out.length / SEGMENT;
    // The marks are SVG paths of M, h, v and Q; a curved prong is near enough straight at this size.
    for (const [, command, values] of (stems + ends).matchAll(/([MhvQ])([^MhvQ]*)/g)) {
        const [a, b, c, d] = values.trim().split(/[ ,]+/).map(Number);
        const [x, y] = cursor;
        if (command === 'M') cursor = [a, b];
        else if (command === 'h') to(x + a, y);
        else if (command === 'v') to(x, y + a);
        else to(c, d);
    }
    return { pieces: out, lines };
}

type Pieces = ReturnType<typeof routeSegments>;

function draftSegments(store: Store, e: number) {
    const parent = rectAt(store, store.from[e]);
    const child = store.from[e] === store.to[e] ? parent : rectAt(store, store.to[e]);
    return routeSegments(draftRoute(parent, child, store.rows[e], store.graph.relations[e]));
}

function writeSegments(store: Store, e: number, { pieces, lines }: Pieces) {
    const [from, to] = [store.segmentStart[e], store.segmentStart[e + 1]];
    store.segments.fill(0, from * SEGMENT, to * SEGMENT);
    store.segments.set(pieces.slice(0, (to - from) * SEGMENT), from * SEGMENT);
    store.dashes.fill(0, from, to);
    if (!store.graph.relations[e].required) store.dashes.fill(1, from, Math.min(to, from + lines));
}

/** Lays every relation's pieces out afresh, sized to what each needs now. */
function packSegments(store: Store, all: Pieces[]) {
    const start = new Uint32Array(all.length + 1);
    all.forEach(({ pieces }, e) => (start[e + 1] = start[e] + Math.max(MIN_SLOTS, pieces.length / SEGMENT)));
    store.segmentStart = start;
    store.segments = new Float32Array(start[all.length] * SEGMENT);
    store.dashes = new Uint8Array(start[all.length]);
    all.forEach((list, e) => writeSegments(store, e, list));
}

function labelsOf(store: Store, keys: string[]): GroupLabel[] {
    const { width, height } = extent(store);
    // Coarse enough that a label has room: about a dozen across the diagram.
    const size = Math.max(1200, Math.max(width, height) / 12);
    const buckets = new Map<string, { x: number; y: number; counts: Map<string, number> }>();
    for (let i = 0; i < store.n; i++) {
        const x = store.X[i] + store.W[i] / 2;
        const y = store.Y[i] + store.H[i] / 2;
        const key = `${Math.floor(x / size)},${Math.floor(y / size)}`;
        const bucket = buckets.get(key) ?? { x: 0, y: 0, counts: new Map<string, number>() };
        bucket.x += x;
        bucket.y += y;
        bucket.counts.set(keys[i], (bucket.counts.get(keys[i]) ?? 0) + 1);
        buckets.set(key, bucket);
    }
    return [...buckets.values()].map(({ x, y, counts }) => {
        const total = [...counts.values()].reduce((sum, count) => sum + count, 0);
        const [text, count] = [...counts].sort((a, b) => b[1] - a[1])[0];
        return { x: x / total, y: y / total, text: count > 1 ? text : total === 1 ? '' : `${total} tables` };
    });
}

export function createStore(graph: SchemaGraph, rects: Map<string, Rect>, prefs: DiagramPrefs): Store {
    const tables = graph.tables.filter((table) => rects.has(table.id));
    const n = tables.length;
    const ids = tables.map((table) => table.id);
    const index = new Map(ids.map((id, i) => [id, i]));
    const relations = graph.relations.filter((entry) => index.has(entry.parent) && index.has(entry.child));
    const boxes = {
        n,
        X: new Float32Array(n),
        Y: new Float32Array(n),
        W: new Float32Array(n),
        H: new Float32Array(n),
    };
    ids.forEach((id, i) => {
        const rect = rects.get(id)!;
        boxes.X[i] = rect.x;
        boxes.Y[i] = rect.y;
        boxes.W[i] = rect.width;
        boxes.H[i] = rect.height;
    });
    const keys = groupNames(tables);
    const groups = [...new Set(keys)];
    const shown = { tables, relations, truncated: graph.truncated };
    const rows = draftRows(shown, rects, prefs);
    const E = relations.length;
    const from = new Uint32Array(E);
    const to = new Uint32Array(E);
    const adjacentStart = new Uint32Array(n + 1);
    relations.forEach((entry, e) => {
        from[e] = index.get(entry.parent)!;
        to[e] = index.get(entry.child)!;
        adjacentStart[from[e]]++;
        if (to[e] !== from[e]) adjacentStart[to[e]]++;
    });
    let sum = 0;
    for (let i = 0; i <= n; i++) adjacentStart[i] = sum += adjacentStart[i];
    const adjacent = new Uint32Array(sum);
    for (let e = E - 1; e >= 0; e--) {
        adjacent[--adjacentStart[from[e]]] = e;
        if (to[e] !== from[e]) adjacent[--adjacentStart[to[e]]] = e;
    }
    const store: Store = {
        ...boxes,
        ids,
        index,
        names: tables.map((table) => table.name),
        tables,
        cards: tables.map((table) => cardText(table, prefs)),
        group: Uint8Array.from(keys, (key) => groups.indexOf(key) % 8),
        relationIds: relations.map((entry) => entry.id),
        relationIndex: new Map(relations.map((entry, e) => [entry.id, e])),
        from,
        to,
        rows: relations.map((entry) => rows.get(entry.id)!),
        segments: new Float32Array(0),
        dashes: new Uint8Array(0),
        segmentStart: new Uint32Array(1),
        adjacentStart,
        adjacent,
        graph: shown,
        grid: buildGrid(boxes, HIT_CELL, true),
        chunks: buildGrid(boxes, CHUNK, false),
        moved: new Set(),
        labels: [],
    };
    store.labels = labelsOf(store, keys);
    packSegments(
        store,
        relations.map((_, e) => draftSegments(store, e)),
    );
    return store;
}

export const relationsOf = (store: Store, i: number) =>
    store.adjacent.subarray(store.adjacentStart[i], store.adjacentStart[i + 1]);

export const hitTable = (store: Store, x: number, y: number) => hitBox(store.grid, store, x, y, store.moved);

/** Moves a table and redraws its lines as plain elbows. */
export function moveTable(store: Store, i: number, x: number, y: number) {
    store.X[i] = x;
    store.Y[i] = y;
    store.moved.add(i);
    for (const e of relationsOf(store, i)) writeSegments(store, e, draftSegments(store, e));
}

/** Swaps in routed lines. A relation with an end that has moved since it was routed stays an elbow. */
export function applyRoutes(store: Store, routes: Map<string, Route>, stale: ReadonlySet<number>) {
    packSegments(
        store,
        store.relationIds.map((id, e) => {
            const route = routes.get(id);
            return route && !stale.has(store.from[e]) && !stale.has(store.to[e])
                ? routeSegments(route)
                : draftSegments(store, e);
        }),
    );
}

/** The relation whose line passes within `reach` of a point, or -1. */
export function hitRelation(store: Store, x: number, y: number, reach: number) {
    const { segments, segmentStart } = store;
    let best = -1;
    let near = reach;
    for (let e = 0; e < store.relationIds.length; e++) {
        for (let k = segmentStart[e] * SEGMENT; k < segmentStart[e + 1] * SEGMENT; k += SEGMENT) {
            const x1 = segments[k];
            const y1 = segments[k + 1];
            const dx = segments[k + 2] - x1;
            const dy = segments[k + 3] - y1;
            const length = dx * dx + dy * dy;
            if (!length) continue;
            const along = Math.max(0, Math.min(1, ((x - x1) * dx + (y - y1) * dy) / length));
            const distance = Math.hypot(x - x1 - along * dx, y - y1 - along * dy);
            if (distance < near) {
                near = distance;
                best = e;
            }
        }
    }
    return best;
}
