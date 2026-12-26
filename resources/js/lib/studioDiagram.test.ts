import { describe, expect, it } from 'vite-plus/test';
import { parseSchemaGraph, scopedGraph, type SchemaGraph, tableId } from './studioDiagram';

describe('postgres schema graph', () => {
    const users = [
        'public',
        'users',
        12,
        [['id', 'integer', true, null]],
        [['users_pkey', true, true, 'id', false]],
        null,
    ];
    const profiles = [
        'public',
        'profiles',
        -1,
        [
            ['id', 'integer', true, null],
            ['user_id', 'integer', false, null],
        ],
        [['profiles_user_id_key', true, false, 'user_id', false]],
        [['profiles_user_fk', 'user_id', 'public', 'users', 'id', 'a', 'c']],
    ];

    it('marks keys and tells how the two sides relate', () => {
        const { tables, relations } = parseSchemaGraph('postgres', [users, profiles]);
        expect(tables[0].columns[0]).toMatchObject({ primary: true, nullable: false });
        expect(tables[1].columns[1]).toMatchObject({ foreign: true, unique: true, primary: false });
        expect(tables[1].rows).toBeNull();
        expect(relations).toMatchObject([
            {
                child: tableId('public', 'profiles'),
                parent: tableId('public', 'users'),
                unique: true,
                required: false,
                onDelete: 'CASCADE',
            },
        ]);
    });

    it('stands in for a referenced table it was not given', () => {
        const { tables } = parseSchemaGraph('postgres', [profiles]);
        expect(tables.map((table) => [table.name, table.external])).toEqual([
            ['profiles', false],
            ['users', true],
        ]);
    });
});

describe('mysql schema graph', () => {
    it('restores the order of composite keys', () => {
        const { tables, relations } = parseSchemaGraph('mysql', [
            [
                'app',
                'lines',
                '3',
                '[[2,"b","int","NO",null],[1,"a","int","NO",null]]',
                null,
                '[[2,"fk","b","app","orders","y","NO ACTION","CASCADE"],[1,"fk","a","app","orders","x","NO ACTION","CASCADE"]]',
            ],
        ]);
        expect(tables[0].columns.map((column) => column.name)).toEqual(['a', 'b']);
        expect(relations[0]).toMatchObject({ columns: ['a', 'b'], parentColumns: ['x', 'y'], unique: false });
    });
});

describe('libsql schema graph', () => {
    it('resolves an implicit reference to the primary key, ignoring case', () => {
        const { relations } = parseSchemaGraph('libsql', [
            [null, 'Users', null, '[[0,"id","INTEGER",0,null,1]]', '[]', '[]'],
            [
                null,
                'posts',
                null,
                '[[0,"user_id","INTEGER",1,null,0]]',
                '[]',
                '[[0,0,"user_id",null,"users",null,"NO ACTION","NO ACTION"]]',
            ],
        ]);
        expect(relations[0]).toMatchObject({ parent: tableId(null, 'Users'), parentColumns: ['id'], required: true });
    });

    it('flags a table whose metadata arrived cut off', () => {
        const { tables, truncated } = parseSchemaGraph('libsql', [[null, 'wide', null, '[[0,"a…', '[]', '[]']], true);
        expect(tables[0].incomplete).toBe(true);
        expect(truncated).toBe(true);
    });
});

describe('scoped graph', () => {
    const table = (id: string) => ({ id }) as SchemaGraph['tables'][number];
    const link = (child: string, parent: string, columns = ['id']) =>
        ({ id: `${child}>${parent}`, child, parent, columns }) as SchemaGraph['relations'][number];
    // items → orders → users → regions, a self-referencing tree and a lone table.
    const graph: SchemaGraph = {
        tables: ['items', 'orders', 'users', 'regions', 'tree', 'lone', 'outside'].map(table),
        relations: [
            link('items', 'orders', ['order_id', 'order_region']),
            link('orders', 'users'),
            link('users', 'regions'),
            link('tree', 'tree'),
            link('tree', 'outside'),
        ],
        truncated: false,
    };
    const ids = (seeds: string[], related: boolean) => {
        const scoped = scopedGraph(graph, new Set(seeds), related);
        return [scoped.tables.map((entry) => entry.id), scoped.relations.map((entry) => entry.id)];
    };

    it('takes one hop in both directions, composite keys included', () => {
        expect(ids(['orders'], true)).toEqual([
            ['items', 'orders', 'users'],
            ['items>orders', 'orders>users'],
        ]);
    });

    it('keeps only the selected tables and the relations between them', () => {
        expect(ids(['orders', 'regions'], false)).toEqual([['orders', 'regions'], []]);
        expect(ids(['orders', 'users'], false)).toEqual([['orders', 'users'], ['orders>users']]);
    });

    it('keeps self relations, and drops relations to tables left out', () => {
        expect(ids(['tree'], false)).toEqual([['tree'], ['tree>tree']]);
        expect(ids(['tree'], true)).toEqual([
            ['tree', 'outside'],
            ['tree>tree', 'tree>outside'],
        ]);
    });

    it('shows a table without relations on its own', () => {
        expect(ids(['lone'], true)).toEqual([['lone'], []]);
    });
});
