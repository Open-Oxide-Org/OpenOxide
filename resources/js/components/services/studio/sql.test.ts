import { describe, expect, it } from 'vite-plus/test';
import type { ColumnInfo, SqlStructure } from '../../../lib/studioStructure';
import {
    changeStatements,
    type Filter,
    filterFor,
    operatorsFor,
    saveError,
    selectQuery,
    tableMeta,
    type TableChanges,
} from './sql';

const item = { name: 'flag', schema: 'public' };
const column = (name: string, type: string, extra: Partial<ColumnInfo> = {}): ColumnInfo => ({
    name,
    type,
    nullable: false,
    default: null,
    extra: [],
    key: null,
    ...extra,
});
const structure = (columns: ColumnInfo[]): SqlStructure => ({
    kind: 'sql',
    badges: [],
    columns: { data: columns },
    indexes: { data: [{ name: 'pk', unique: true, primary: true, columns: ['id'], method: 'btree' }] },
    foreignKeys: { data: [] },
    ddl: { data: '' },
});
const meta = tableMeta(
    structure([
        column('id', 'bigint'),
        column('name', 'text'),
        column('note', 'text', { nullable: true }),
        column('made', 'timestamp with time zone', { default: 'now()' }),
    ]),
    'postgres',
)!;

const where = (filters: Filter[], engine: 'postgres' | 'mysql' | 'libsql' = 'postgres') =>
    selectQuery(item, engine, { filters, sort: null, meta, limit: 1 });

describe('filters', () => {
    it('joins several with AND and keeps large integers bare', () => {
        expect(
            where([
                { column: 'id', operator: '=', value: '9223372036854775807' },
                { column: 'note', operator: 'IS NULL', value: '' },
            ]),
        ).toBe('SELECT * FROM "public"."flag" WHERE "id" = 9223372036854775807 AND "note" IS NULL LIMIT 1;');
    });

    it('escapes quotes and wildcards on each family', () => {
        const filter: Filter = { column: 'name', operator: 'starts with', value: "a'%_!" };
        expect(where([filter])).toContain(`CAST("name" AS TEXT) ILIKE 'a''!%!_!!%' ESCAPE '!'`);
        expect(where([filter], 'mysql')).toContain("CAST(`name` AS CHAR) LIKE 'a''!%!_!!%' ESCAPE '!'");
        expect(where([{ ...filter, operator: 'not contains' }], 'libsql')).toContain(
            `CAST("name" AS TEXT) NOT LIKE '%a''!%!_!!%' ESCAPE '!'`,
        );
        expect(where([{ ...filter, operator: 'ends with', value: 'z' }])).toContain(`ILIKE '%z'`);
    });

    it('writes lists and truth values', () => {
        expect(where([{ column: 'id', operator: 'in', value: '1, 2,' }])).toContain('"id" IN (1, 2)');
        expect(where([{ column: 'name', operator: 'is false', value: '' }])).toContain('"name" = FALSE');
    });

    it('orders by identity only while no sort is asked for', () => {
        const query = selectQuery(item, 'postgres', { filters: [], sort: null, meta, limit: 1, orderBy: ['id'] });
        expect(query).toContain('ORDER BY "id" LIMIT 1');
    });

    it('offers what the type can answer', () => {
        expect(operatorsFor('boolean')).not.toContain('=');
        expect(operatorsFor('bigint')).not.toContain('contains');
        expect(filterFor('on', 'boolean', true, true)).toMatchObject({ operator: 'is false' });
        expect(filterFor('name', 'text', null, true)).toMatchObject({ operator: 'IS NOT NULL' });
        expect(filterFor('doc', 'jsonb', { a: 1 }, true)).toBeNull();
    });
});

describe('what a new row takes', () => {
    it('tells the four blanks apart', () => {
        expect(meta.columns.map((entry) => entry.blank)).toEqual(['required', 'required', 'null', 'default']);
    });

    it('knows the databases that number a key themselves', () => {
        const [rowid] = tableMeta(structure([column('id', 'INTEGER', { key: 'PK' })]), 'libsql')!.columns;
        expect(rowid.blank).toBe('auto');
        const serial = column('id', 'integer', { default: "nextval('flag_id_seq'::regclass)" });
        expect(tableMeta(structure([serial]), 'postgres')!.columns[0].blank).toBe('auto');
    });

    it('lists the values of a MySQL enum', () => {
        const mood = column('id', "enum('a','b''c')");
        expect(tableMeta(structure([mood]), 'mysql')!.columns[0].options).toEqual(['a', "b'c"]);
    });
});

describe('save errors', () => {
    const changes: TableChanges = {
        rows: {
            '["1"]': { where: { id: '1' }, values: { name: 'x' }, original: { name: 'y' }, deleted: false },
        },
        inserts: [{ id: 7, values: { name: 'z', note: null } }],
    };
    const statements = changeStatements(changes, item, 'postgres', meta);

    it('names the row and the column that failed', () => {
        const failed = saveError('Statement 2 of 4 failed: duplicate key value.', statements, () => 'Row 12');
        expect(failed).toEqual({
            message: 'Row 12, name failed: duplicate key value. Nothing was saved.',
            row: '["1"]',
            column: 'name',
        });
        const draft = saveError('Statement 3 of 4 failed: null value in column "note"', statements);
        expect(draft).toMatchObject({ row: 'new-7', column: 'note' });
    });
});
