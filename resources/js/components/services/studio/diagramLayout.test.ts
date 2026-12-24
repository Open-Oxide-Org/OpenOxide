import { describe, expect, it } from 'vite-plus/test';
import { parseSchemaGraph } from '../../../lib/studioDiagram';
import {
    type DiagramPrefs,
    type Layout,
    LAYOUTS,
    layoutTables,
    type Rect,
    relationRoutes,
    ROW_HEIGHT,
    DIVIDER_GAP,
    tableSize,
} from './diagramLayout';

const prefs = (layout: Layout): DiagramPrefs => ({
    layout,
    columns: 'all',
    types: true,
    keys: true,
    indexes: false,
    nullability: true,
    hideUnrelated: false,
    minimap: false,
});

/** A hub with many children, a chain, a separate pair and some loose tables of very uneven height. */
const rows = Array.from({ length: 30 }, (_, index) => {
    const parent =
        index === 0 || index >= 24 ? null : index < 14 ? 0 : index === 23 ? 22 : index === 22 ? null : index - 1;
    const columns = Array.from({ length: 1 + ((index * 7) % 30) }, (_, column) => [`c${column}`, 'text', true, null]);
    const keys = parent === null ? null : [[`fk${index}`, 'c0', 'public', `t${parent}`, 'c0', 'a', 'a']];
    return ['public', `t${index}`, null, columns, null, keys];
});

const collisions = (rects: Rect[]) =>
    rects.flatMap((a, index) =>
        rects
            .slice(index + 1)
            .filter((b) => a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height),
    ).length;

describe('diagram layouts', () => {
    const graph = parseSchemaGraph('postgres', rows);

    it.each(Object.keys(LAYOUTS) as Layout[])('%s places every table without overlap', (layout) => {
        const rects = [...layoutTables(graph, prefs(layout)).values()];
        expect(rects).toHaveLength(graph.tables.length);
        expect(rects.every((rect) => Number.isFinite(rect.x) && Number.isFinite(rect.y))).toBe(true);
        expect(collisions(rects)).toBe(0);
    });

    it.each(Object.keys(LAYOUTS) as Layout[])('%s routes every line clear of every card', (layout) => {
        const rects = layoutTables(graph, prefs(layout));
        const routes = [...relationRoutes(graph, rects, prefs(layout)).values()];
        expect(routes).toHaveLength(graph.relations.length);
        const under = routes.flatMap(({ points }) =>
            points.slice(1).flatMap((end, index) => {
                const start = points[index];
                return [...rects.values()].filter(
                    (rect) =>
                        Math.min(start.x, end.x) < rect.x + rect.width - 1 &&
                        Math.max(start.x, end.x) > rect.x + 1 &&
                        Math.min(start.y, end.y) < rect.y + rect.height - 1 &&
                        Math.max(start.y, end.y) > rect.y + 1,
                );
            }),
        );
        expect(under).toEqual([]);
    });

    it.each(Object.keys(LAYOUTS) as Layout[])('%s copes with no tables and with one', (layout) => {
        expect(layoutTables(parseSchemaGraph('postgres', []), prefs(layout)).size).toBe(0);
        expect(layoutTables(parseSchemaGraph('postgres', [rows[0]]), prefs(layout)).size).toBe(1);
    });
});

describe('the line between keys and other columns', () => {
    const [table] = parseSchemaGraph('postgres', [rows[0]]).tables;
    const column = table.columns[0];
    const height = (keys: boolean[]) =>
        tableSize(
            { ...table, columns: keys.map((primary, index) => ({ ...column, name: `c${index}`, primary })) },
            prefs('LR'),
        ).height;

    it('adds its air to the card height only where the two kinds meet', () => {
        expect(height([true, false, false, false])).toBe(height([true, true, true, true]) + DIVIDER_GAP);
        expect(height([false, false, false, false])).toBe(height([true, true, true, true]));
        expect(height([true, false, false, false])).toBeGreaterThan(ROW_HEIGHT * 4);
    });
});
