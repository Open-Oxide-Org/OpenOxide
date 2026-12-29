/** Geometry of the schema diagram, shared by the canvas and the image export so both draw the same picture. */
import dagre from '@dagrejs/dagre';
import type { DiagramColumn, DiagramRelation, DiagramTable, SchemaGraph } from '../../../lib/studioDiagram';
import {
    crossings,
    pathOf,
    type Point,
    type Port,
    RADIUS,
    routeLines,
    sharedLength,
    type Side,
    STUB,
} from './diagramRouting';

export const LAYOUTS = {
    LR: 'Tree, left to right',
    TB: 'Tree, top down',
    circle: 'Circle',
    grid: 'Grid',
    cluster: 'Clusters',
} as const;

export type Layout = keyof typeof LAYOUTS;

export interface DiagramPrefs {
    layout: Layout;
    columns: 'all' | 'keys' | 'none';
    types: boolean;
    keys: boolean;
    indexes: boolean;
    nullability: boolean;
    hideUnrelated: boolean;
    minimap: boolean;
}

export const HEADER_HEIGHT = 36;
export const ROW_HEIGHT = 24;
export const BODY_PADDING = 4;
/** A row, left to right: padding, key icon, name, type, nullable mark, padding. */
export const ROW_LEFT = 10;
export const ROW_RIGHT = 6;
export const ICON_SLOT = 20;
/** The room a second key icon takes after its column's name. */
export const SECOND_ICON = 14;
export const TYPE_GAP = 8;
export const NULL_SLOT = 9;
/** After a foreign key's name: its quiet link dot, which becomes the jump arrow. */
export const JUMP_SLOT = 16;
/** The air around the line between the keys and the other columns. */
export const DIVIDER_GAP = 9;
/** The advance of one character of 12px monospace text, as names are set. */
export const CHARACTER = 7.3;
/** The same at 11px, as types are set. */
export const TYPE_CHARACTER = 6.6;
/** The least room between two lines ending on the same side of a card. */
const PORT_GAP = 9;
const MIN_HEIGHT = 72;

export const isKey = (column: DiagramColumn) => column.primary || column.foreign || column.unique;

export type KeyRole = 'primary' | 'foreign' | 'unique';

/** Most telling first: the first takes the icon column, a second follows the name. */
export const keyRoles = (column: DiagramColumn): KeyRole[] =>
    (['primary', 'foreign', 'unique'] as const).filter(
        (role) => column[role] && !(role === 'unique' && column.primary),
    );

/** Keys lead, so what relates a table is read before what fills it. */
export const shownColumns = (table: DiagramTable, mode: DiagramPrefs['columns']) =>
    mode === 'none'
        ? []
        : [...table.columns.filter(isKey), ...(mode === 'all' ? table.columns.filter((c) => !isKey(c)) : [])];

/** The row the divider sits above, or -1 when the card shows only keys or only other columns. */
export const dividerRow = (columns: DiagramColumn[]) =>
    columns.findIndex((column, row) => row > 0 && !isKey(column) && isKey(columns[row - 1]));

const SHORT_TYPES: [RegExp, string][] = [
    [/^character varying/, 'varchar'],
    [/^character(?=\(|$)/, 'char'],
    [/^timestamp(\(\d\))? with time zone/, 'timestamptz$1'],
    [/^timestamp(\(\d\))? without time zone/, 'timestamp$1'],
    [/^time(\(\d\))? with time zone/, 'timetz$1'],
    [/^time(\(\d\))? without time zone/, 'time$1'],
    [/^double precision/, 'float8'],
    [/^integer/, 'int'],
    [/^boolean/, 'bool'],
];

export const shortType = (type: string) =>
    SHORT_TYPES.reduce((value, [pattern, short]) => value.replace(pattern, short), type);

export const shownIndexes = (table: DiagramTable, prefs: DiagramPrefs) =>
    prefs.indexes ? table.indexes.filter((index) => !index.primary) : [];

export const indexLabel = (index: DiagramTable['indexes'][number]) =>
    `${index.unique ? 'unique ' : ''}(${index.columns.join(', ')})`;

export const tableNote = (table: DiagramTable) =>
    table.external ? 'Outside this schema' : table.incomplete ? 'Too large to read in full' : null;

const compact = new Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 });

/** The header's aside: how many columns the table has, and about how many rows. */
export function tableSummary(table: DiagramTable) {
    if (table.external) return '';
    return [`${table.columns.length}c`, table.rows ? `~${compact.format(table.rows)}r` : null]
        .filter(Boolean)
        .join(' · ');
}

export function tableSize(table: DiagramTable, prefs: DiagramPrefs) {
    const columns = shownColumns(table, prefs.columns);
    const indexes = shownIndexes(table, prefs);
    const lines = columns.length + indexes.length + (tableNote(table) ? 1 : 0);
    const widest = Math.max(
        // The name, its summary and the two jump buttons.
        table.name.length * 8.2 + tableSummary(table).length * 6.2 + 76,
        ...columns.map(
            (column) =>
                // The two is the card's border.
                2 +
                ROW_LEFT +
                (prefs.keys ? ICON_SLOT + (keyRoles(column).length > 1 ? SECOND_ICON : 0) : 0) +
                column.name.length * CHARACTER +
                (column.foreign ? JUMP_SLOT : 0) +
                (prefs.types ? TYPE_GAP + Math.min(shortType(column.type).length, 18) * TYPE_CHARACTER : 0) +
                NULL_SLOT +
                ROW_RIGHT,
        ),
        // Set at 10px.
        ...indexes.map((index) => indexLabel(index).length * 6 + 24),
    );
    return {
        width: Math.round(Math.min(340, Math.max(230, widest))),
        height: Math.max(
            // Room for a name to stay readable when it is all a far-off card shows.
            MIN_HEIGHT,
            HEADER_HEIGHT +
                (lines ? lines * ROW_HEIGHT + BODY_PADDING * 2 : 0) +
                (dividerRow(columns) < 0 ? 0 : DIVIDER_GAP) +
                2,
        ),
    };
}

export interface Rect {
    x: number;
    y: number;
    width: number;
    height: number;
}

export function relatedIds(relations: DiagramRelation[]) {
    return new Set(relations.flatMap((relation) => [relation.child, relation.parent]));
}

type Size = { width: number; height: number };
type Sizes = Map<string, Size>;
type Placed = Map<string, Rect>;

const GAP = 80;
/** Room between ranks of a tree, where the lines turn. */
const RANK_GAP = 120;

/** Every table's neighbours by foreign key, itself excluded. */
export function adjacency(tables: DiagramTable[], relations: DiagramRelation[]) {
    const links = new Map(tables.map((table) => [table.id, new Set<string>()]));
    for (const { child, parent } of relations) {
        if (child === parent || !links.has(child) || !links.has(parent)) continue;
        links.get(child)!.add(parent);
        links.get(parent)!.add(child);
    }
    return links;
}

type Links = ReturnType<typeof adjacency>;

/** Connected tables, breadth first from the busiest one, each with its distance from it. Largest group first. */
function components(links: Links) {
    const degree = (id: string) => links.get(id)!.size;
    const seen = new Set<string>();
    const groups: { id: string; depth: number; via: string | null }[][] = [];
    for (const root of [...links.keys()].sort((a, b) => degree(b) - degree(a))) {
        if (seen.has(root)) continue;
        seen.add(root);
        const group = [{ id: root, depth: 0, via: null as string | null }];
        for (let head = 0; head < group.length; head++) {
            const { id, depth } = group[head];
            for (const next of [...links.get(id)!].sort((a, b) => degree(b) - degree(a))) {
                if (seen.has(next)) continue;
                seen.add(next);
                group.push({ id: next, depth: depth + 1, via: id });
            }
        }
        groups.push(group);
    }
    return groups.sort((a, b) => b.length - a.length);
}

function bounds(rects: Iterable<Rect>) {
    const all = [...rects];
    const x = Math.min(...all.map((rect) => rect.x));
    const y = Math.min(...all.map((rect) => rect.y));
    return {
        x,
        y,
        width: Math.max(...all.map((rect) => rect.x + rect.width)) - x,
        height: Math.max(...all.map((rect) => rect.y + rect.height)) - y,
    };
}

/** Fills columns shortest first, so tables of uneven height still make a compact block. */
function masonry(ids: string[], sizes: Sizes, span = 0): Placed {
    const placed: Placed = new Map();
    if (!ids.length) return placed;
    const width = Math.max(...ids.map((id) => sizes.get(id)!.width));
    const area = ids.reduce((total, id) => total + (width + GAP) * (sizes.get(id)!.height + GAP), 0);
    const across = span ? Math.floor((span + GAP) / (width + GAP)) : Math.round(Math.sqrt(area * 1.6) / (width + GAP));
    const count = Math.max(1, Math.min(ids.length, across));
    const heights = Array<number>(count).fill(0);
    for (const id of ids) {
        const column = heights.indexOf(Math.min(...heights));
        placed.set(id, { x: column * (width + GAP), y: heights[column], ...sizes.get(id)! });
        heights[column] += sizes.get(id)!.height + GAP;
    }
    return placed;
}

/** Rows of blocks, tallest first, each moved as a whole. */
function pack(blocks: Placed[]): Placed {
    const boxes = blocks
        .map((block) => ({ block, box: bounds(block.values()) }))
        .sort((a, b) => b.box.height - a.box.height);
    const area = boxes.reduce((total, { box }) => total + (box.width + GAP * 2) * (box.height + GAP * 2), 0);
    const limit = Math.max(Math.sqrt(area * 1.6), ...boxes.map(({ box }) => box.width));
    const placed: Placed = new Map();
    let x = 0;
    let y = 0;
    let tallest = 0;
    for (const { block, box } of boxes) {
        if (x && x + box.width > limit) {
            x = 0;
            y += tallest + GAP * 2;
            tallest = 0;
        }
        for (const [id, rect] of block) placed.set(id, { ...rect, x: rect.x - box.x + x, y: rect.y - box.y + y });
        x += box.width + GAP * 2;
        tallest = Math.max(tallest, box.height);
    }
    return placed;
}

const overlaps = (rects: Rect[], gap: number) =>
    rects.some((a, index) =>
        rects
            .slice(index + 1)
            .some(
                (b) =>
                    a.x < b.x + b.width + gap &&
                    b.x < a.x + a.width + gap &&
                    a.y < b.y + b.height + gap &&
                    b.y < a.y + a.height + gap,
            ),
    );

const diagonal = ({ width, height }: Size) => Math.hypot(width, height);

/** Places tables round a circle, each taking an arc in proportion to its size. */
function ring(ids: string[], sizes: Sizes, radius: number): Rect[] {
    const total = ids.reduce((sum, id) => sum + diagonal(sizes.get(id)!) + GAP, 0);
    let travelled = 0;
    return ids.map((id) => {
        const size = sizes.get(id)!;
        const arc = diagonal(size) + GAP;
        const angle = ((travelled + arc / 2) / total) * Math.PI * 2 - Math.PI / 2;
        travelled += arc;
        return {
            x: Math.cos(angle) * radius - size.width / 2,
            y: Math.sin(angle) * radius - size.height / 2,
            ...size,
        };
    });
}

/** The smallest circle, to within a few percent, on which nothing overlaps what is already placed. */
function clearRing(ids: string[], sizes: Sizes, from: number, placed: Rect[]) {
    let radius = Math.max(from, ids.reduce((sum, id) => sum + diagonal(sizes.get(id)!) * 0.7, 0) / (Math.PI * 2));
    let rects = ring(ids, sizes, radius);
    while (overlaps([...placed, ...rects], GAP / 2)) {
        radius = radius * 1.06 + 10;
        rects = ring(ids, sizes, radius);
    }
    return { radius, rects };
}

/** Neighbours end up side by side: walk the relations, group by group. */
const circle = (links: Links, sizes: Sizes): Placed => {
    const ids = components(links).flatMap((group) => {
        // Depth first keeps each branch in one arc, which crosses far fewer lines than breadth first.
        const inside = new Set(group.map((member) => member.id));
        const children = new Map<string, string[]>();
        for (const { id, via } of group) {
            if (via === null) continue;
            const found = children.get(via);
            if (found) found.push(id);
            else children.set(via, [id]);
        }
        const walk = (id: string): string[] => {
            if (!inside.delete(id)) return [];
            return [id, ...(children.get(id) ?? []).flatMap(walk)];
        };
        return walk(group[0].id);
    });
    const { rects } = clearRing(ids, sizes, 0, []);
    return new Map(ids.map((id, index) => [id, rects[index]]));
};

/** One island per connected group: its busiest table in the middle, the rest in rings by distance. */
function island(group: ReturnType<typeof components>[number], sizes: Sizes): Placed {
    const root = sizes.get(group[0].id)!;
    const placed: Placed = new Map([[group[0].id, { x: -root.width / 2, y: -root.height / 2, ...root }]]);
    let radius = diagonal(root) / 2;
    for (let depth = 1; ; depth++) {
        // Breadth-first order already keeps the children of one table together.
        const ids = group.filter((member) => member.depth === depth).map((member) => member.id);
        if (!ids.length) return placed;
        const next = clearRing(ids, sizes, radius + 120, [...placed.values()]);
        radius = next.radius;
        ids.forEach((id, index) => placed.set(id, next.rects[index]));
    }
}

function clusters(links: Links, sizes: Sizes): Placed {
    const groups = components(links);
    const blocks = groups.filter((group) => group.length > 1).map((group) => island(group, sizes));
    const alone = groups.filter((group) => group.length === 1).map((group) => group[0].id);
    if (alone.length) blocks.push(masonry(alone, sizes));
    return pack(blocks);
}

/**
 * Related tables are ranked parents first. A rank too long for a landscape canvas wraps into neighbouring
 * columns (rows, top down), and tables without relations sit in their own block underneath.
 */
function tree(graph: SchemaGraph, sizes: Sizes, direction: 'LR' | 'TB'): Placed {
    const related = relatedIds(graph.relations);
    const placed: Placed = new Map();
    const layout = new dagre.graphlib.Graph();
    layout.setGraph({ rankdir: direction, nodesep: 36, ranksep: 110 });
    layout.setDefaultEdgeLabel(() => ({}));
    for (const id of related) layout.setNode(id, { ...sizes.get(id) });
    for (const relation of graph.relations) {
        if (relation.parent !== relation.child) layout.setEdge(relation.parent, relation.child);
    }
    dagre.layout(layout);

    const [main, cross] = direction === 'LR' ? (['x', 'y'] as const) : (['y', 'x'] as const);
    const [depth, breadth] = direction === 'LR' ? (['width', 'height'] as const) : (['height', 'width'] as const);
    const ranks = new Map<number, string[]>();
    for (const id of related) {
        const key = Math.round(layout.node(id)[main]);
        ranks.set(key, [...(ranks.get(key) ?? []), id]);
    }
    const area = [...related].reduce(
        (total, id) => total + (sizes.get(id)!.width + RANK_GAP) * (sizes.get(id)!.height + 56),
        0,
    );
    const limit = Math.max(
        direction === 'LR' ? Math.sqrt(area / 1.5) : Math.sqrt(area * 1.5),
        ...[...related].map((id) => sizes.get(id)![breadth]),
    );

    // Side by side in a top-down rank, two cards need room for a line's stub from each.
    const beside = direction === 'TB' ? 80 : 44;
    let along = 0;
    for (const [, ids] of [...ranks].sort((a, b) => a[0] - b[0])) {
        ids.sort((a, b) => layout.node(a)[cross] - layout.node(b)[cross]);
        const columns: { ids: string[]; length: number }[] = [];
        for (const id of ids) {
            const size = sizes.get(id)![breadth];
            const column = columns.at(-1);
            if (column && column.length + beside + size <= limit) {
                column.ids.push(id);
                column.length += beside + size;
            } else columns.push({ ids: [id], length: size });
        }
        columns.forEach((column, index) => {
            let across = -column.length / 2;
            for (const id of column.ids) {
                const size = sizes.get(id)!;
                const at = { [main]: along, [cross]: across } as { x: number; y: number };
                placed.set(id, { ...at, ...size });
                across += size[breadth] + beside;
            }
            const thickness = Math.max(...column.ids.map((id) => sizes.get(id)![depth]));
            along += thickness + (index === columns.length - 1 ? RANK_GAP : GAP);
        });
    }

    const isolated = graph.tables.filter((table) => !related.has(table.id)).map((table) => table.id);
    const above = placed.size ? bounds(placed.values()) : null;
    // As wide as what is above, so the loose tables add little height.
    const block = masonry(isolated, sizes, above?.width);
    for (const [id, rect] of block) {
        placed.set(id, above ? { ...rect, x: rect.x + above.x, y: rect.y + above.y + above.height + GAP * 1.5 } : rect);
    }
    return placed;
}

export function layoutTables(graph: SchemaGraph, prefs: DiagramPrefs): Placed {
    const sizes: Sizes = new Map(graph.tables.map((table) => [table.id, tableSize(table, prefs)]));
    if (!sizes.size) return new Map();
    if (prefs.layout === 'LR' || prefs.layout === 'TB') return tree(graph, sizes, prefs.layout);
    const links = adjacency(graph.tables, graph.relations);
    if (prefs.layout === 'circle') return circle(links, sizes);
    if (prefs.layout === 'cluster') return clusters(links, sizes);
    const order = components(links).flatMap((group) => group.map((member) => member.id));
    return masonry(order, sizes);
}

const columnCentre = (table: DiagramTable, rect: Rect, name: string | undefined, prefs: DiagramPrefs) => {
    const columns = shownColumns(table, prefs.columns);
    const row = columns.findIndex((column) => column.name === name);
    if (row < 0) return rect.y + HEADER_HEIGHT / 2;
    const divider = dividerRow(columns);
    const above = (tableNote(table) ? ROW_HEIGHT : 0) + (divider >= 0 && row >= divider ? DIVIDER_GAP : 0);
    return rect.y + 1 + HEADER_HEIGHT + BODY_PADDING + above + (row + 0.5) * ROW_HEIGHT;
};

/** Which side of each card a line uses: the facing ones, or the same one for cards stacked above each other. */
function sides(parent: Rect, child: Rect): [Side, Side] {
    if (parent !== child) {
        if (child.x >= parent.x + parent.width + STUB * 2) return ['right', 'left'];
        if (parent.x >= child.x + child.width + STUB * 2) return ['left', 'right'];
    }
    return ['right', 'right'];
}

/**
 * Moves ends that would land on each other apart, keeping their order and staying as close to their rows as
 * they can, within the card.
 */
function spread(ports: Port[], rect: Rect) {
    const [top, bottom] = [rect.y + 8, rect.y + rect.height - 8];
    const gap = Math.min(PORT_GAP, (bottom - top) / Math.max(1, ports.length - 1));
    const groups: { ports: Port[]; wanted: number; at: number }[] = [];
    for (const port of [...ports].sort((a, b) => a.y - b.y)) {
        let group = { ports: [port], wanted: port.y, at: port.y };
        for (;;) {
            const before = groups.at(-1);
            if (!before || before.at + before.ports.length * gap <= group.at) break;
            groups.pop();
            const merged = [...before.ports, ...group.ports];
            const wanted = (before.wanted * before.ports.length + group.wanted * group.ports.length) / merged.length;
            const room = (merged.length - 1) * gap;
            group = { ports: merged, wanted, at: Math.min(Math.max(wanted - room / 2, top), bottom - room) };
        }
        groups.push(group);
    }
    for (const group of groups) group.ports.forEach((port, index) => (port.y = Math.round(group.at + index * gap)));
}

/** How far out from a card its marks reach; the line proper, and so its dashes, starts here. */
export const MARK = 20;
export const RING = 3.5;

/**
 * One end of a crow's foot line: the mark nearest the table says how many, the one further out whether any.
 * A ring means "none is allowed", so only an optional end has one.
 */
function marker({ x, y, side }: Port, many: boolean, optional: boolean) {
    const dx = side === 'left' ? -1 : 1;
    const bar = (along: number) => `M${x + dx * along} ${y - 5}v10`;
    const prong = (dy: number) => `M${x + dx * 11} ${y}Q${x + dx * 4} ${y} ${x} ${y + dy}`;
    const near = many ? prong(-5.5) + prong(5.5) : bar(6);
    return {
        // The wire's last stretch, solid under the marks and kept when zoomed out hides them.
        stem: `M${x} ${y}h${dx * MARK}`,
        path: `${near}${optional ? '' : bar(10)}`,
        ring: optional ? { x: x + dx * 14.5, y } : null,
    };
}

export interface Drawing {
    /** Broken where unrelated lines pass over it, for a line at rest. */
    line: string;
    /** Unbroken, for a line that stands out and for the pointer. */
    solid: string;
    stems: string;
    ends: string;
    rings: Point[];
}

export interface Route extends Drawing {
    points: Point[];
    bundle: string;
    /** How far down its card each end is, to redraw the line while a card moves. */
    rows: [number, number];
}

function draw(points: Point[], from: Port, to: Port, relation: DiagramRelation, cuts: Point[] = []): Drawing {
    const marks = [marker(from, false, !relation.required), marker(to, !relation.unique, true)];
    const trimmed = [...points];
    trimmed[0] = { x: from.x + (from.side === 'left' ? -MARK : MARK), y: from.y };
    trimmed[trimmed.length - 1] = { x: to.x + (to.side === 'left' ? -MARK : MARK), y: to.y };
    return {
        // Dashes already part where lines cross, and a light can only follow them unbroken.
        line: pathOf(trimmed, relation.required ? cuts : []),
        solid: pathOf(trimmed),
        stems: marks.map((mark) => mark.stem).join(''),
        ends: marks.map((mark) => mark.path).join(''),
        rings: marks.flatMap((mark) => (mark.ring ? [mark.ring] : [])),
    };
}

/** A plain elbow between the right rows and sides, for while a card is being dragged. */
export function draftRoute(parent: Rect, child: Rect, rows: Route['rows'], relation: DiagramRelation) {
    const [fromSide, toSide] = sides(parent, child);
    const port = (rect: Rect, side: Side, row: number) => ({
        x: side === 'left' ? rect.x : rect.x + rect.width,
        y: rect.y + row,
        side,
    });
    const from = port(parent, fromSide, rows[0]);
    const to = port(child, toSide, rows[1]);
    const stub = ({ x, side }: Port) => x + (side === 'left' ? -STUB : STUB);
    const [a, b] = [stub(from), stub(to)];
    const turn = fromSide !== toSide ? (a + b) / 2 : fromSide === 'right' ? Math.max(a, b) : Math.min(a, b);
    const points = [from, { x: turn, y: from.y }, { x: turn, y: to.y }, to];
    return { points, ...draw(points, from, to, relation) };
}

/**
 * Every relation's line and end marks, shared by the canvas and the image export. Relations to the same key
 * from the same side share one end on it and, where they can, one trunk. Required and optional ones are kept
 * apart, since they are drawn differently.
 */
export function relationRoutes(graph: SchemaGraph, rects: Map<string, Rect>, prefs: DiagramPrefs) {
    const tables = new Map(graph.tables.map((table) => [table.id, table]));
    const drawn = graph.relations.filter((relation) => rects.has(relation.parent) && rects.has(relation.child));
    const faces = new Map<string, { rect: Rect; ports: Port[] }>();
    const port = (id: string, side: Side, y: number) => {
        const rect = rects.get(id)!;
        const made = { x: side === 'left' ? rect.x : rect.x + rect.width, y, side };
        const face = faces.get(`${side}:${id}`) ?? { rect, ports: [] };
        face.ports.push(made);
        faces.set(`${side}:${id}`, face);
        return made;
    };
    const row = (id: string, column: string) => columnCentre(tables.get(id)!, rects.get(id)!, column, prefs);

    const ends = drawn.map((relation) => {
        const [from, to] = sides(rects.get(relation.parent)!, rects.get(relation.child)!);
        const key = JSON.stringify([relation.parent, relation.parentColumns, from]);
        return { relation, from, to, key, bundle: `${key}:${relation.required}` };
    });
    const bundles = new Set(ends.map((end) => end.bundle));
    const shared = new Map<string, Port>();
    const lines = ends.map(({ relation, from, to, key, bundle }) => {
        let start = shared.get(bundle);
        if (!start) {
            // Solid above and dashed below, where one key has both.
            const both = bundles.has(`${key}:true`) && bundles.has(`${key}:false`);
            const offset = both ? (relation.required ? -6 : 6) : 0;
            start = port(relation.parent, from, row(relation.parent, relation.parentColumns[0]) + offset);
            shared.set(bundle, start);
        }
        return { from: start, to: port(relation.child, to, row(relation.child, relation.columns[0])), bundle };
    });
    for (const { ports, rect } of faces.values()) spread(ports, rect);
    const paths = routeLines([...rects.values()], lines);
    const cuts = crossings(
        paths,
        lines.map((line) => line.bundle),
    );
    return new Map<string, Route>(
        drawn.map((relation, index) => {
            const { from, to, bundle } = lines[index];
            const rows: Route['rows'] = [from.y - rects.get(relation.parent)!.y, to.y - rects.get(relation.child)!.y];
            return [
                relation.id,
                { points: paths[index], bundle, rows, ...draw(paths[index], from, to, relation, cuts[index]) },
            ];
        }),
    );
}

/** How far down its card each end of a relation's line leaves, before the lines are routed. */
export function draftRows(graph: SchemaGraph, rects: Map<string, Rect>, prefs: DiagramPrefs) {
    const tables = new Map(graph.tables.map((table) => [table.id, table]));
    const row = (id: string, column: string) => {
        const rect = rects.get(id);
        return rect ? columnCentre(tables.get(id)!, rect, column, prefs) - rect.y : 0;
    };
    return new Map<string, Route['rows']>(
        graph.relations.map((relation) => [
            relation.id,
            [row(relation.parent, relation.parentColumns[0]), row(relation.child, relation.columns[0])],
        ]),
    );
}

/** How much of each line, from its parent's end, a line drawn after it covers: the later one carries the light there. */
export function trunks(routes: Map<string, Route>) {
    const bundles = new Map<string, [string, Route][]>();
    for (const entry of routes) {
        const members = bundles.get(entry[1].bundle);
        if (members) members.push(entry);
        else bundles.set(entry[1].bundle, [entry]);
    }
    const covered = new Map<string, number>();
    for (const members of bundles.values()) {
        members.forEach(([id, route], index) => {
            let shared = 0;
            for (let later = index + 1; later < members.length; later++) {
                shared = Math.max(shared, sharedLength(route.points, members[later][1].points));
            }
            covered.set(id, Math.max(0, shared - RADIUS));
        });
    }
    return covered;
}

export const relationTitle = (relation: DiagramRelation, names: Map<string, string>) =>
    [
        `${names.get(relation.child)} (${relation.columns.join(', ')}) → ${names.get(relation.parent)} (${relation.parentColumns.join(', ')})`,
        `${relation.unique ? 'One to one' : 'Many to one'}, ${relation.required ? 'required' : 'optional'}`,
        `On delete ${relation.onDelete.toLowerCase()}, on update ${relation.onUpdate.toLowerCase()}`,
    ].join('\n');
