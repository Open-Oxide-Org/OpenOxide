import { describe, expect, it } from 'vite-plus/test';
import { parseSchemaGraph } from '../../../lib/studioDiagram';
import { type DiagramPrefs, draftRoute, layoutTables, type Rect, relationRoutes, type Route } from './diagramLayout';
import { crossings, type Point, sharedLength, STUB } from './diagramRouting';

const prefs: DiagramPrefs = {
    layout: 'LR',
    columns: 'all',
    types: true,
    keys: true,
    indexes: false,
    nullability: true,
    hideUnrelated: false,
    minimap: false,
};

/** A table keyed by `id`, with one column per parent it refers to; `?` marks a nullable one. */
const table = (name: string, ...parents: string[]) => {
    const keys = parents.map((entry, index) => ({ to: entry.replace('?', ''), optional: entry.endsWith('?'), index }));
    return [
        'public',
        name,
        null,
        [['id', 'int', true, null], ...keys.map((key) => [`fk${key.index}`, 'int', !key.optional, null])],
        null,
        keys.length
            ? keys.map((key) => [`${name}_${key.index}`, `fk${key.index}`, 'public', key.to, 'id', 'a', 'a'])
            : null,
    ];
};

const route = (rows: unknown[][], rects?: Record<string, [number, number]>) => {
    const graph = parseSchemaGraph('postgres', rows);
    const placed = rects
        ? new Map<string, Rect>(
              graph.tables.map((entry) => {
                  const [x, y] = rects[entry.name];
                  return [entry.id, { x, y, width: 230, height: 120 }];
              }),
          )
        : layoutTables(graph, prefs);
    const routes = relationRoutes(graph, placed, prefs);
    return { graph, placed, routes: graph.relations.map((relation) => routes.get(relation.id)!) };
};

const starts = (routes: Route[]) => new Set(routes.map(({ points: [start] }) => `${start.x},${start.y}`));

const entered = (routes: Route[], rects: Rect[]) =>
    routes.flatMap(({ points }) =>
        points.slice(1).flatMap((end, index) => {
            const start = points[index];
            return rects.filter(
                (rect) =>
                    Math.min(start.x, end.x) < rect.x + rect.width - 1 &&
                    Math.max(start.x, end.x) > rect.x + 1 &&
                    Math.min(start.y, end.y) < rect.y + rect.height - 1 &&
                    Math.max(start.y, end.y) > rect.y + 1,
            );
        }),
    );

const cuts = (routes: Route[], bundles = routes.map((entry) => entry.bundle)) =>
    new Set(
        crossings(
            routes.map((entry) => entry.points),
            bundles,
        )
            .flat()
            .map(({ x, y }) => `${x},${y}`),
    );

describe('wire bundling', () => {
    const children = Array.from({ length: 15 }, (_, index) => table(`child${index}`, 'hub'));

    it('gives every line to one key a single shared end', () => {
        const { routes, placed } = route([table('hub'), ...children]);
        expect(starts(routes).size).toBe(1);
        expect(entered(routes, [...placed.values()])).toEqual([]);
    });

    it('keeps required and optional lines on two ends and never breaks a line against its own bundle', () => {
        const { routes } = route([table('hub'), ...children, table('loose', 'hub?'), table('spare', 'hub?')]);
        expect(starts(routes).size).toBe(2);
        expect(new Set(routes.map((entry) => entry.bundle)).size).toBe(2);
        expect(cuts(routes.filter((entry) => entry.bundle.endsWith('true'))).size).toBe(0);
    });

    it('crosses less than the same lines each with a trunk of their own', () => {
        const hubs = ['a', 'b', 'c'];
        const rows = [
            ...hubs.map((name) => table(name)),
            ...Array.from({ length: 12 }, (_, index) => table(`t${index}`, hubs[index % 3], hubs[(index + 1) % 3])),
        ];
        const { routes } = route(rows);
        // Each line its own bundle: what a break at every crossing of one hub's lines would count.
        const apart = cuts(
            routes,
            routes.map(String).map((_, index) => `${index}`),
        );
        expect(starts(routes).size).toBeLessThanOrEqual(6);
        expect(cuts(routes).size).toBeLessThan(apart.size);
    });
});

describe('where lines part', () => {
    const trunk = [
        { x: 0, y: 0 },
        { x: 50, y: 0 },
    ];
    const up = [...trunk, { x: 50, y: -80 }, { x: 90, y: -80 }];

    it('measures the run two lines share', () => {
        expect(sharedLength(up, [...trunk, { x: 50, y: 80 }])).toBe(50);
        expect(sharedLength(up, [...trunk, { x: 50, y: -30 }, { x: 90, y: -30 }])).toBe(80);
        expect(
            sharedLength(up, [
                { x: 0, y: 0 },
                { x: 20, y: 0 },
                { x: 20, y: -80 },
            ]),
        ).toBe(20);
        expect(sharedLength(up, up)).toBe(170);
    });
});

describe('wire ends', () => {
    const rows = [table('parent'), table('child', 'parent')];

    it('leaves and arrives on the facing sides of a child dragged to the left', () => {
        const rects = { parent: [600, 0], child: [0, 300] } as Record<string, [number, number]>;
        const { routes, placed, graph } = route(rows, rects);
        const [{ points }] = routes;
        const [from, next] = points;
        expect(from.x).toBe(600);
        expect(next.x).toBeLessThanOrEqual(600 - STUB);
        expect(points.at(-1)!.x).toBe(230);
        expect(entered(routes, [...placed.values()])).toEqual([]);

        const [parent, child] = ['parent', 'child'].map((name) =>
            placed.get(graph.tables.find((entry) => entry.name === name)!.id)!,
        );
        const draft = draftRoute(parent, child, routes[0].rows, graph.relations[0]);
        // Twenty out of the parent's left edge, at the key's row, where the marks end.
        expect(draft.solid.startsWith(`M580 ${from.y}`)).toBe(true);
        expect(draft.stems).toContain(`M600 ${from.y}h-20`);
    });

    it('loops a self-reference out of the right side of its card', () => {
        const { routes, placed } = route([table('node', 'node')]);
        const [rect] = placed.values();
        const [{ points }] = routes;
        const right = rect.x + rect.width;
        expect([points[0].x, points.at(-1)!.x]).toEqual([right, right]);
        expect(Math.max(...points.map((point: Point) => point.x))).toBeGreaterThanOrEqual(right + STUB);
        expect(entered(routes, [rect])).toEqual([]);
    });

    it('rings only an end that may be empty', () => {
        const [required] = route(rows).routes;
        const [optional] = route([table('parent'), table('child', 'parent?')]).routes;
        expect(required.rings).toHaveLength(1);
        expect(optional.rings).toHaveLength(2);
    });
});
