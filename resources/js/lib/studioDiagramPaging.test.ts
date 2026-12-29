import { DatabaseSync } from 'node:sqlite';
import { describe, expect, it } from 'vite-plus/test';
import { loadSchemaGraph, SCHEMA_PAGE_TABLES, type SchemaProgress, tableId } from './studioDiagram';
import type { StudioRead } from './studioStructure';

const name = (index: number) => `t${String(index).padStart(5, '0')}`;

/** A real SQLite database where each table references the one before it, read under the host's caps. */
function database(count: number, rowCap = 1000) {
    const db = new DatabaseSync(':memory:');
    db.exec('BEGIN');
    for (let index = 0; index < count; index++) {
        const parent = index ? `, parent_id INTEGER REFERENCES ${name(index - 1)}(id)` : '';
        db.exec(`CREATE TABLE ${name(index)} (id INTEGER PRIMARY KEY${parent})`);
    }
    db.exec('COMMIT');
    const queries: string[] = [];
    const read: StudioRead = async (query) => {
        queries.push(query);
        const statement = db.prepare(query);
        statement.setReturnArrays(true);
        const rows = statement.all() as unknown as unknown[][];
        return { columns: [], rows: rows.slice(0, rowCap), truncated: rows.length > rowCap };
    };
    return { read, queries };
}

describe('paged schema loading', () => {
    it('loads every table past the single-reply cap', async () => {
        const { read, queries } = database(2450);
        const progress: SchemaProgress[] = [];
        const graph = await loadSchemaGraph('libsql', read, { onProgress: (next) => progress.push(next) });

        expect(graph.tables).toHaveLength(2450);
        expect(graph.relations).toHaveLength(2449);
        expect(graph.truncated).toBe(false);
        expect(graph.tables.some((table) => table.external)).toBe(false);
        expect(graph.tables[1000].id).toBe(tableId(null, name(1000)));
        expect(progress[0]).toEqual({ tables: 0, total: 2450 });
        expect(progress.at(-1)).toEqual({ tables: 2450, total: 2450 });
        // The count, then five pages.
        expect(queries).toHaveLength(6);
    });

    it('asks for smaller pages when the byte cap cuts one short', async () => {
        const { read } = database(SCHEMA_PAGE_TABLES + 7, 120);
        const graph = await loadSchemaGraph('libsql', read);

        expect(graph.tables).toHaveLength(SCHEMA_PAGE_TABLES + 7);
        expect(graph.truncated).toBe(false);
    });

    it('says so when not even one table fits', async () => {
        const { read } = database(3, 0);

        expect(await loadSchemaGraph('libsql', read)).toMatchObject({ tables: [], truncated: true });
    });

    it('still loads when the tables cannot be counted', async () => {
        const { read } = database(3);
        const progress: SchemaProgress[] = [];
        const graph = await loadSchemaGraph(
            'libsql',
            (query) => (query.startsWith('SELECT COUNT') ? Promise.reject(new Error('refused')) : read(query)),
            { onProgress: (next) => progress.push(next) },
        );

        expect(graph.tables).toHaveLength(3);
        expect(progress.at(-1)).toEqual({ tables: 3, total: null });
    });

    it('asks for no more pages once cancelled', async () => {
        const { read, queries } = database(SCHEMA_PAGE_TABLES * 3);
        let cancelled = false;
        await loadSchemaGraph('libsql', read, {
            cancelled: () => cancelled,
            onProgress: ({ tables }) => {
                cancelled = tables > 0;
            },
        });

        expect(queries).toHaveLength(2);
    });
});
