import { describe, expect, it, vi } from 'vite-plus/test';
import type { DiagramRelation, DiagramTable, SchemaGraph } from '../../../lib/studioDiagram';
import { createHighlightStore } from './diagramHighlight';
import { createJob } from './diagramJobs';
import { type DiagramPrefs, draftRows, layoutTables, relationRoutes, trunks } from './diagramLayout';
import { crossings, GAP, type Point, RADIUS, sharedLength } from './diagramRouting';
import { perform } from './diagramWork';

const table = (name: string): DiagramTable => ({
    id: name,
    name,
    schema: 'public',
    external: false,
    incomplete: false,
    rows: null,
    indexes: [],
    columns: ['id', 'parent_id'].map((column) => ({
        name: column,
        type: 'int',
        primary: column === 'id',
        foreign: column !== 'id',
        unique: false,
        nullable: false,
        indexed: false,
        default: null,
    })),
});

const relation = (child: string, parent: string): DiagramRelation => ({
    id: `${child}>${parent}`,
    constraint: `${child}_${parent}`,
    child,
    parent,
    columns: ['parent_id'],
    parentColumns: ['id'],
    required: true,
    unique: false,
    onDelete: 'NO ACTION',
    onUpdate: 'NO ACTION',
});

const graph: SchemaGraph = {
    tables: ['a', 'b', 'c', 'd', 'e'].map(table),
    relations: [relation('b', 'a'), relation('c', 'a'), relation('d', 'b'), relation('e', 'e')],
    truncated: false,
};

const prefs: DiagramPrefs = {
    layout: 'LR',
    columns: 'keys',
    types: true,
    keys: true,
    indexes: false,
    nullability: true,
    hideUnrelated: false,
    minimap: true,
};

/** Every upright run against every level run, as `crossings` did before it sorted them. */
function everyCrossing(routes: Point[][], bundles: string[]) {
    return routes.map((points, index) =>
        points.slice(1).flatMap((end, at) => {
            const start = points[at];
            if (start.x !== end.x) return [];
            const top = Math.min(start.y, end.y) + RADIUS + GAP;
            const bottom = Math.max(start.y, end.y) - RADIUS - GAP;
            const ys = routes.flatMap((other, run) =>
                other.slice(1).flatMap((b, i) => {
                    const a = other[i];
                    const under =
                        bundles[run] !== bundles[index] &&
                        a.y === b.y &&
                        a.y > top &&
                        a.y < bottom &&
                        Math.min(a.x, b.x) < end.x &&
                        Math.max(a.x, b.x) > end.x;
                    return under ? [a.y] : [];
                }),
            );
            return [...new Set(ys)].sort((a, b) => (end.y > start.y ? a - b : b - a)).map((y) => ({ x: end.x, y }));
        }),
    );
}

describe('large schemas', () => {
    it('finds the same crossings as comparing every pair of runs', () => {
        let seed = 7;
        const random = () => (seed = (seed * 48271) % 2147483647) % 400;
        const routes = Array.from({ length: 40 }, () => {
            const [x, y, turn, toY, toX] = [random(), random(), random(), random(), random()];
            return [
                { x, y },
                { x: turn, y },
                { x: turn, y: toY },
                { x: toX, y: toY },
            ];
        });
        const bundles = routes.map((_, index) => `bundle${index % 9}`);
        const found = crossings(routes, bundles);
        expect(found.flat().length).toBeGreaterThan(20);
        expect(found).toEqual(everyCrossing(routes, bundles));
    });

    it('measures a trunk against the later lines of its own bundle only', () => {
        const rects = layoutTables(graph, prefs);
        const routes = relationRoutes(graph, rects, prefs);
        const drawn = [...routes];
        const expected = drawn.map(([id, route], index) => {
            const later = drawn.slice(index + 1).filter(([, other]) => other.bundle === route.bundle);
            const shared = Math.max(0, ...later.map(([, other]) => sharedLength(route.points, other.points)));
            return [id, Math.max(0, shared - RADIUS)];
        });
        expect(trunks(routes)).toEqual(new Map(expected as [string, number][]));
    });

    it('gives an unrouted line the same ends as its route', () => {
        const rects = layoutTables(graph, prefs);
        const rows = draftRows(graph, rects, prefs);
        const routes = relationRoutes(graph, rects, prefs);
        // The child's end is moved only to keep clear of another on the same side, which none here is.
        expect(rows.get('d>b')).toEqual(routes.get('d>b')!.rows);
    });
});

describe('standing out', () => {
    it('marks only what stands out, and leaves the fading to the canvas', () => {
        vi.useFakeTimers();
        const store = createHighlightStore();
        store.graph(graph);
        store.select('b');
        expect(store.focusing()).toBe('all');
        expect(['b', 'a', 'd', 'b>a', 'd>b'].map(store.of)).toEqual(['focus', 'near', 'near', 'near', 'near']);
        expect(['c', 'e', 'c>a', 'e>e'].map(store.of)).toEqual([null, null, null, null]);
        store.select(null);
        expect(store.focusing()).toBeNull();
        store.match(new Set(['c']));
        expect([store.focusing(), store.of('c'), store.of('a')]).toEqual(['tables', 'near', null]);
        vi.useRealTimers();
    });
});

describe('diagram work', () => {
    it('is done on the page, after it has painted, where no worker can run', () => {
        vi.useFakeTimers();
        vi.spyOn(console, 'warn').mockImplementation(() => {});
        const job = createJob(() => {
            throw new Error('no workers');
        });
        const stale = vi.fn();
        const done = vi.fn();
        job.run({ kind: 'layout', graph, prefs }, stale);
        job.run({ kind: 'layout', graph, prefs }, done);
        expect(done).not.toHaveBeenCalled();
        vi.runAllTimers();
        expect(stale).not.toHaveBeenCalled();
        expect(done).toHaveBeenCalledWith(perform({ kind: 'layout', graph, prefs }));
        vi.useRealTimers();
        vi.restoreAllMocks();
    });
});
