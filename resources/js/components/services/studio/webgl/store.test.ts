import { describe, expect, it } from 'vite-plus/test';
import type { DiagramRelation, DiagramTable, SchemaGraph } from '../../../../lib/studioDiagram';
import { type DiagramPrefs, layoutTables, relationRoutes } from '../diagramLayout';
import { fitRect, MAX_ZOOM, MIN_ZOOM, zoomAt } from './camera';
import { LOD, Tier, tierOf } from './lod';
import { buildGrid, hitBox } from './spatial';
import {
    applyRoutes,
    createStore,
    groupNames,
    hitRelation,
    hitTable,
    moveTable,
    relationsOf,
    routeSegments,
    SEGMENT,
} from './store';

const table = (name: string): DiagramTable => ({
    id: name,
    name,
    schema: 'public',
    external: false,
    incomplete: false,
    rows: null,
    indexes: [],
    columns: ['id', 'parent_id', 'note'].map((column) => ({
        name: column,
        type: 'integer',
        primary: column === 'id',
        foreign: column === 'parent_id',
        unique: false,
        nullable: column === 'note',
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

const prefs: DiagramPrefs = {
    layout: 'grid',
    columns: 'all',
    types: true,
    keys: true,
    indexes: false,
    nullability: true,
    hideUnrelated: false,
    minimap: false,
};

const graph: SchemaGraph = {
    tables: ['user_a', 'user_b', 'user_c', 'order_d'].map(table),
    relations: [relation('user_b', 'user_a'), relation('user_c', 'user_a'), relation('order_d', 'order_d')],
    truncated: false,
};

const rects = () => layoutTables(graph, prefs);

/** Deterministic, so a failure can be repeated. */
function random(seed: number) {
    return () => (seed = (seed * 16807) % 2147483647) / 2147483647;
}

describe('the flat store', () => {
    it('holds every table and relation in typed arrays', () => {
        const laid = rects();
        const store = createStore(graph, laid, prefs);
        expect(store.n).toBe(4);
        store.ids.forEach((id, i) => {
            expect([store.X[i], store.Y[i], store.W[i], store.H[i]]).toEqual(
                [laid.get(id)!.x, laid.get(id)!.y, laid.get(id)!.width, laid.get(id)!.height].map(Math.fround),
            );
        });
        expect([...relationsOf(store, store.index.get('user_a')!)]).toEqual([0, 1]);
        // A relation of a table with itself is listed once.
        expect([...relationsOf(store, store.index.get('order_d')!)]).toEqual([2]);
        expect(store.cards[0].rows.map((row) => [row.name, row.type, row.nullable, row.roles])).toEqual([
            ['id', 'int', false, ['primary']],
            ['parent_id', 'int', false, ['foreign']],
            ['note', 'int', true, []],
        ]);
        expect(store.group[0]).toBe(store.group[1]);
        expect(store.group[0]).not.toBe(store.group[3]);
    });

    it('leaves out a relation whose table is not drawn', () => {
        const laid = rects();
        laid.delete('user_a');
        expect(createStore(graph, laid, prefs).relationIds).toEqual(['order_d>order_d']);
    });

    it('turns a route and its marks into straight pieces, rounding its corners', () => {
        const pieces = routeSegments({
            points: [
                { x: 0, y: 0 },
                { x: 10, y: 0 },
                { x: 10, y: 20 },
            ],
            stems: 'M0 0h20',
            ends: 'M11 0Q4 0 0 -5.5M6 -5v10',
        });
        const { points, lines } = { points: pieces.pieces, lines: pieces.lines };
        // Two straight runs and the corner between them in three.
        expect(lines).toBe(5);
        expect(points.slice(0, 4)).toEqual([0, 0, 5, 0]);
        expect(points.slice(16, 20)).toEqual([10, 5, 10, 20]);
        expect(points.slice(20)).toEqual([0, 0, 20, 0, 11, 0, 0, -5.5, 6, -5, 6, 5]);
    });

    it('dashes the line of an optional relation, not its marks', () => {
        const optional = { ...graph, relations: [{ ...relation('user_b', 'user_a'), required: false }] };
        const store = createStore(optional, rects(), prefs);
        expect(store.dashes[0]).toBe(1);
        expect(store.dashes.some((dash) => dash === 0)).toBe(true);
    });

    it('redraws the lines of a dragged table, and finds them under the pointer', () => {
        const store = createStore(graph, rects(), prefs);
        const i = store.index.get('user_b')!;
        const before = store.segments.slice();
        moveTable(store, i, 5000, 5000);
        expect(store.segments).not.toEqual(before);
        expect(hitTable(store, 5001, 5001)).toBe(i);
        const k = store.segmentStart[0] * SEGMENT;
        const [x1, y1, x2, y2] = store.segments.subarray(k, k + SEGMENT);
        expect(hitRelation(store, (x1 + x2) / 2, (y1 + y2) / 2, 2)).toBeGreaterThanOrEqual(0);
        expect(hitRelation(store, 1e6, 1e6, 6)).toBe(-1);
    });

    it('takes routed lines, except for tables moved since they were routed', () => {
        const laid = rects();
        const store = createStore(graph, laid, prefs);
        const routes = relationRoutes(graph, laid, prefs);
        applyRoutes(store, routes, new Set());
        const [first] = routes.get('user_b>user_a')!.points;
        expect([...store.segments.subarray(0, 2)]).toEqual([first.x, first.y].map(Math.fround));
        const elbow = createStore(graph, laid, prefs);
        applyRoutes(store, routes, new Set(store.ids.map((_, i) => i)));
        expect([...store.segments.subarray(0, 4)]).toEqual([...elbow.segments.subarray(0, 4)]);
    });
});

describe('group names', () => {
    it('goes by two words where one covers most of a large schema', () => {
        const many = Array.from({ length: 30 }, (_, i) => table(i < 25 ? `app_core_${i}` : `auth_group_${i}`));
        expect(new Set(groupNames(many))).toEqual(new Set(['app_core', 'auth']));
        expect(groupNames(graph.tables)).toEqual(['user', 'user', 'user', 'order']);
    });
});

describe('the spatial grid', () => {
    it('finds the same box as checking every one', () => {
        const next = random(7);
        const n = 500;
        const boxes = {
            n,
            X: Float32Array.from({ length: n }, () => next() * 8000 - 1000),
            Y: Float32Array.from({ length: n }, () => next() * 5000 - 1000),
            W: Float32Array.from({ length: n }, () => 50 + next() * 700),
            H: Float32Array.from({ length: n }, () => 50 + next() * 700),
        };
        const grid = buildGrid(boxes, 512, true);
        for (let k = 0; k < 2000; k++) {
            const x = next() * 10000 - 2000;
            const y = next() * 7000 - 2000;
            let brute = -1;
            for (let i = 0; i < n; i++) {
                if (
                    x >= boxes.X[i] &&
                    y >= boxes.Y[i] &&
                    x <= boxes.X[i] + boxes.W[i] &&
                    y <= boxes.Y[i] + boxes.H[i]
                ) {
                    brute = i;
                }
            }
            expect(hitBox(grid, boxes, x, y)).toBe(brute);
        }
    });

    it('lists each box once when it does not cover', () => {
        const store = createStore(graph, rects(), prefs);
        expect([...store.chunks.items].sort((a, b) => a - b)).toEqual([0, 1, 2, 3]);
    });
});

describe('levels of detail', () => {
    it('picks by zoom', () => {
        expect(tierOf(0.03)).toBe(Tier.Blocks);
        expect(tierOf(LOD.cards)).toBe(Tier.Cards);
        expect(tierOf(LOD.names)).toBe(Tier.Names);
        expect(tierOf(LOD.columns)).toBe(Tier.Columns);
        expect(tierOf(2)).toBe(Tier.Columns);
    });

    it('zooms about a point and fits within limits', () => {
        const camera = { x: 10, y: 20, zoom: 0.5 };
        const next = zoomAt(camera, 2, 100, 100);
        expect((100 - next.x) / next.zoom).toBeCloseTo((100 - camera.x) / camera.zoom);
        expect(zoomAt(camera, 100, 0, 0).zoom).toBe(MAX_ZOOM);
        expect(fitRect({ x: 0, y: 0, width: 1e7, height: 10 }, 800, 600).zoom).toBe(MIN_ZOOM);
        expect(fitRect({ x: 0, y: 0, width: 100, height: 100 }, 800, 600).zoom).toBe(1);
    });
});
