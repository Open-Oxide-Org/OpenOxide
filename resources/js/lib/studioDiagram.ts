/** The whole schema as a graph for the studio's Diagram view, read a page of tables at a time, one row per table. */
import { type StudioEngine, sqlFamily } from './studioCompletion';
import { type ColumnInfo, type IndexInfo, markKeys, PG_ACTIONS, type StudioRead } from './studioStructure';

export interface DiagramColumn {
    name: string;
    type: string;
    nullable: boolean;
    default: string | null;
    primary: boolean;
    unique: boolean;
    indexed: boolean;
    foreign: boolean;
}

export interface DiagramTable {
    id: string;
    schema: string | null;
    name: string;
    /** The catalog's estimate, where the engine keeps one. */
    rows: number | null;
    columns: DiagramColumn[];
    indexes: IndexInfo[];
    /** Its metadata was too large to arrive whole. */
    incomplete: boolean;
    /** Referenced by a foreign key, but not among the tables read. */
    external: boolean;
}

export interface DiagramRelation {
    id: string;
    constraint: string;
    /** The referencing table. */
    child: string;
    /** The referenced table. */
    parent: string;
    columns: string[];
    parentColumns: string[];
    /** Whether at most one child row can point at a parent row. */
    unique: boolean;
    /** Whether every child row has to point at a parent. */
    required: boolean;
    onUpdate: string;
    onDelete: string;
}

export interface SchemaGraph {
    tables: DiagramTable[];
    relations: DiagramRelation[];
    truncated: boolean;
}

export type SqlDialect = ReturnType<typeof sqlFamily>;

const POSTGRES_TABLES = `FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p', 'f') AND NOT c.relispartition
 AND n.nspname <> 'information_schema' AND n.nspname !~ '^pg_'`;

// The page is cut before the lookups run, so skipped tables cost nothing.
const postgres = (page: string) => `SELECT c.nspname, c.relname,
 CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint END,
 (SELECT json_agg(json_build_array(a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull,
    (SELECT left(pg_catalog.pg_get_expr(d.adbin, d.adrelid), 80) FROM pg_catalog.pg_attrdef d WHERE d.adrelid = c.oid AND d.adnum = a.attnum)) ORDER BY a.attnum)
    FROM pg_catalog.pg_attribute a WHERE a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped),
 (SELECT json_agg(json_build_array(i.relname, x.indisunique, x.indisprimary, pg_catalog.pg_get_indexdef(x.indexrelid, k.n, true),
    x.indpred IS NOT NULL OR NOT x.indisvalid) ORDER BY i.relname, k.n)
    FROM pg_catalog.pg_index x JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid
    CROSS JOIN LATERAL generate_series(1, x.indnkeyatts) AS k(n) WHERE x.indrelid = c.oid),
 (SELECT json_agg(json_build_array(f.conname, a.attname, fn.nspname, ft.relname, fa.attname, f.confupdtype, f.confdeltype) ORDER BY f.conname, k.n)
    FROM pg_catalog.pg_constraint f JOIN pg_catalog.pg_class ft ON ft.oid = f.confrelid
    JOIN pg_catalog.pg_namespace fn ON fn.oid = ft.relnamespace
    CROSS JOIN LATERAL unnest(f.conkey, f.confkey) WITH ORDINALITY AS k(col, ref, n)
    JOIN pg_catalog.pg_attribute a ON a.attrelid = f.conrelid AND a.attnum = k.col
    JOIN pg_catalog.pg_attribute fa ON fa.attrelid = f.confrelid AND fa.attnum = k.ref
    WHERE f.conrelid = c.oid AND f.contype = 'f')
FROM (SELECT c.oid, n.nspname, c.relname, c.reltuples ${POSTGRES_TABLES}
 ORDER BY n.nspname, c.relname ${page}) c
ORDER BY 1, 2`;

const mysqlScope = (column: string) =>
    `(${column} = DATABASE() OR DATABASE() IS NULL AND ${column} NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys'))`;

const MYSQL_TABLES = `FROM information_schema.tables t
WHERE t.table_type IN ('BASE TABLE', 'SYSTEM VERSIONED') AND ${mysqlScope('t.table_schema')}`;

// JSON_ARRAYAGG keeps no order, so every member carries its ordinal. Only the outer rows are paged: joining
// the page inside each aggregate keeps MariaDB from narrowing information_schema and is many times slower.
const mysql = (page: string) => `SELECT t.table_schema, t.table_name, t.table_rows, c.j, i.j, f.j
FROM information_schema.tables t
LEFT JOIN (SELECT table_schema s, table_name n,
   JSON_ARRAYAGG(JSON_ARRAY(ordinal_position, column_name, column_type, is_nullable, LEFT(column_default, 80))) j
   FROM information_schema.columns WHERE ${mysqlScope('table_schema')} GROUP BY table_schema, table_name) c
 ON c.s = t.table_schema AND c.n = t.table_name
LEFT JOIN (SELECT table_schema s, table_name n,
   JSON_ARRAYAGG(JSON_ARRAY(seq_in_index, index_name, non_unique, column_name)) j
   FROM information_schema.statistics WHERE ${mysqlScope('table_schema')} GROUP BY table_schema, table_name) i
 ON i.s = t.table_schema AND i.n = t.table_name
LEFT JOIN (SELECT k.table_schema s, k.table_name n, JSON_ARRAYAGG(JSON_ARRAY(k.ordinal_position, k.constraint_name, k.column_name,
   k.referenced_table_schema, k.referenced_table_name, k.referenced_column_name, r.update_rule, r.delete_rule)) j
   FROM information_schema.key_column_usage k JOIN information_schema.referential_constraints r
   ON r.constraint_schema = k.constraint_schema AND r.constraint_name = k.constraint_name AND r.table_name = k.table_name
   WHERE k.referenced_table_name IS NOT NULL AND ${mysqlScope('k.table_schema')} GROUP BY k.table_schema, k.table_name) f
 ON f.s = t.table_schema AND f.n = t.table_name
WHERE t.table_type IN ('BASE TABLE', 'SYSTEM VERSIONED') AND ${mysqlScope('t.table_schema')}
ORDER BY 1, 2 ${page}`;

const LIBSQL_TABLES = `FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite!_%' ESCAPE '!'`;

const libsql = (page: string) => `SELECT NULL, m.name, NULL,
 (SELECT json_group_array(json_array(cid, name, type, "notnull", substr(dflt_value, 1, 80), pk)) FROM pragma_table_xinfo(m.name)),
 (SELECT json_group_array(json_array(x.seqno, l.name, l."unique", l.origin, x.name, l.partial))
    FROM pragma_index_list(m.name) AS l, pragma_index_info(l.name) AS x),
 (SELECT json_group_array(json_array(seq, id, "from", NULL, "table", "to", on_update, on_delete)) FROM pragma_foreign_key_list(m.name))
FROM (SELECT name ${LIBSQL_TABLES} ORDER BY name ${page}) m
ORDER BY m.name`;

/** Tables asked for at once: under the host's 1,000-row cap, older agents included. */
export const SCHEMA_PAGE_TABLES = 500;

const PAGES: Record<SqlDialect, (page: string) => string> = { postgres, mysql, libsql };
const TABLES: Record<SqlDialect, string> = { postgres: POSTGRES_TABLES, mysql: MYSQL_TABLES, libsql: LIBSQL_TABLES };

export const schemaGraphQuery = (dialect: SqlDialect, offset: number, limit = SCHEMA_PAGE_TABLES) =>
    PAGES[dialect](`LIMIT ${limit} OFFSET ${offset}`);

export const schemaCountQuery = (dialect: SqlDialect) => `SELECT COUNT(*) ${TABLES[dialect]}`;

export const tableId = (schema: string | null, name: string) => JSON.stringify([schema, name]);

const text = (value: unknown) =>
    value === null || value === undefined ? '' : typeof value === 'string' ? value : JSON.stringify(value);
const optional = (value: unknown) => (value === null || value === undefined ? null : text(value));
const truthy = (value: unknown) => value === true || Number(value) === 1;

/** A JSON list cell, which some drivers hand over as text. `null` when it was cut off. */
function list(cell: unknown): unknown[][] | null {
    if (cell === null || cell === undefined) return [];
    try {
        const value: unknown = typeof cell === 'string' ? JSON.parse(cell) : cell;
        if (!Array.isArray(value)) return null;
        return value.map((entry: unknown) => (typeof entry === 'string' ? JSON.parse(entry) : entry) as unknown[]);
    } catch {
        return null;
    }
}

/** MySQL and libSQL rows lead with their position within the column list, index or key. */
const ordered = (rows: unknown[][]) => [...rows].sort((a, b) => Number(a[0]) - Number(b[0]));

interface RawColumn extends ColumnInfo {
    primary: boolean;
}

function readColumns(dialect: SqlDialect, rows: unknown[][]): RawColumn[] {
    const column = (name: unknown, type: unknown, nullable: boolean, fallback: unknown, primary = false) => ({
        name: text(name),
        type: text(type),
        nullable,
        default: optional(fallback),
        extra: [],
        key: null,
        primary,
    });
    if (dialect === 'postgres') {
        return rows.map(([name, type, notNull, fallback]) => column(name, type, !truthy(notNull), fallback));
    }
    if (dialect === 'mysql') {
        // MariaDB spells a missing default as the word NULL; a string default arrives quoted there.
        return ordered(rows).map(([, name, type, nullable, fallback]) =>
            column(name, type, text(nullable) === 'YES', fallback === 'NULL' ? null : fallback),
        );
    }
    return ordered(rows).map(([, name, type, notNull, fallback, primary]) =>
        // SQLite allows NULL in a declared primary key, but no schema means it to.
        column(name, type, !truthy(notNull) && Number(primary) === 0, fallback, Number(primary) > 0),
    );
}

function readIndexes(dialect: SqlDialect, rows: unknown[][]): IndexInfo[] {
    const indexes = new Map<string, IndexInfo>();
    const add = (name: unknown, unique: boolean, primary: boolean, partial: boolean, column: unknown) => {
        const index = indexes.get(text(name)) ?? {
            name: text(name),
            unique,
            primary,
            partial,
            columns: [],
            method: '',
        };
        indexes.set(index.name, index);
        index.columns.push(column === null ? '(expression)' : text(column).replace(/^"(.*)"$/, '$1'));
    };
    if (dialect === 'postgres') {
        for (const [name, unique, primary, column, partial] of rows) {
            add(name, truthy(unique), truthy(primary), truthy(partial), column);
        }
    } else if (dialect === 'mysql') {
        for (const [, name, nonUnique, column] of ordered(rows)) {
            add(name, Number(nonUnique) === 0, name === 'PRIMARY', false, column);
        }
    } else {
        for (const [, name, unique, origin, column, partial] of ordered(rows)) {
            add(name, truthy(unique), origin === 'pk', truthy(partial), column);
        }
    }
    return [...indexes.values()];
}

interface RawKey {
    constraint: string;
    columns: string[];
    schema: string | null;
    table: string;
    parentColumns: string[];
    onUpdate: string;
    onDelete: string;
}

function readKeys(dialect: SqlDialect, rows: unknown[][]): RawKey[] {
    const keys = new Map<string, RawKey>();
    // MySQL and libSQL lead with the ordinal, which the sort consumes.
    const members = dialect === 'postgres' ? rows : ordered(rows).map((row) => row.slice(1));
    for (const [constraint, column, schema, table, target, onUpdate, onDelete] of members) {
        const action = (value: unknown) =>
            dialect === 'postgres' ? (PG_ACTIONS[text(value)] ?? text(value)) : text(value);
        const key = keys.get(text(constraint)) ?? {
            constraint: dialect === 'libsql' ? `foreign key ${text(constraint)}` : text(constraint),
            columns: [],
            schema: optional(schema),
            table: text(table),
            parentColumns: [],
            onUpdate: action(onUpdate),
            onDelete: action(onDelete),
        };
        keys.set(text(constraint), key);
        key.columns.push(text(column));
        if (target !== null) key.parentColumns.push(text(target));
    }
    return [...keys.values()];
}

const sameColumns = (a: string[], b: string[]) => a.length === b.length && a.every((column) => b.includes(column));

export function parseSchemaGraph(dialect: SqlDialect, rows: unknown[][], truncated = false): SchemaGraph {
    const keys: { child: DiagramTable; key: RawKey }[] = [];
    const tables = rows.map(([schemaName, tableName, estimate, ...cells]): DiagramTable => {
        const schema = optional(schemaName);
        const name = text(tableName);
        const [columnRows, indexRows, keyRows] = cells.map(list);
        const columns = readColumns(dialect, columnRows ?? []);
        const indexes = readIndexes(dialect, indexRows ?? []);
        const declared = columns.filter((column) => column.primary);
        markKeys(columns, indexes);
        // An INTEGER PRIMARY KEY in SQLite has no index to mark it.
        const primary = new Set([
            ...declared.map((column) => column.name),
            ...indexes.filter((index) => index.primary).flatMap((index) => index.columns),
        ]);
        const foreign = readKeys(dialect, keyRows ?? []);
        const referencing = new Set(foreign.flatMap((key) => key.columns));
        const count = estimate === null || estimate === undefined ? NaN : Number(estimate);
        const table: DiagramTable = {
            id: tableId(schema, name),
            schema,
            name,
            rows: Number.isFinite(count) && count >= 0 ? count : null,
            columns: columns.map((column) => ({
                name: column.name,
                type: column.type,
                nullable: column.nullable,
                default: column.default,
                primary: primary.has(column.name),
                unique: indexes.some(
                    (index) =>
                        index.unique && !index.primary && !index.partial && sameColumns(index.columns, [column.name]),
                ),
                indexed: column.key !== null,
                foreign: referencing.has(column.name),
            })),
            indexes,
            incomplete: !columnRows || !indexRows || !keyRows,
            external: false,
        };
        keys.push(...foreign.map((key) => ({ child: table, key })));
        return table;
    });

    // SQLite and MySQL match table names without regard to case.
    const fold = (value: string) => (dialect === 'postgres' ? value : value.toLowerCase());
    const lookup = (schema: string | null, name: string) => fold(tableId(schema, name));
    const known = new Map(tables.map((table) => [lookup(table.schema, table.name), table]));

    const relations = keys.map(({ child, key }): DiagramRelation => {
        const schema = dialect === 'libsql' ? null : key.schema;
        let parent = known.get(lookup(schema, key.table));
        if (!parent) {
            parent = {
                id: tableId(schema, key.table),
                schema,
                name: key.table,
                rows: null,
                columns: [],
                indexes: [],
                incomplete: false,
                external: true,
            };
            known.set(lookup(schema, key.table), parent);
            tables.push(parent);
        }
        const primary = child.columns.filter((column) => column.primary).map((column) => column.name);
        return {
            id: JSON.stringify([child.id, key.constraint]),
            constraint: key.constraint,
            child: child.id,
            parent: parent.id,
            columns: key.columns,
            // SQLite leaves the columns out when the key references the primary key implicitly.
            parentColumns: key.parentColumns.length
                ? key.parentColumns
                : parent.columns.filter((column) => column.primary).map((column) => column.name),
            unique:
                (primary.length > 0 && sameColumns(primary, key.columns)) ||
                child.indexes.some(
                    (index) => index.unique && !index.partial && sameColumns(index.columns, key.columns),
                ),
            required: key.columns.every(
                (name) => child.columns.find((column) => column.name === name)?.nullable === false,
            ),
            onUpdate: key.onUpdate,
            onDelete: key.onDelete,
        };
    });

    return { tables, relations, truncated };
}

export interface SchemaProgress {
    tables: number;
    /** `null` when the database would not count them. */
    total: number | null;
}

export interface SchemaLoad {
    onProgress?: (progress: SchemaProgress) => void;
    /** Once true, no further page is asked for. */
    cancelled?: () => boolean;
}

export async function loadSchemaGraph(
    engine: StudioEngine,
    read: StudioRead,
    { onProgress, cancelled }: SchemaLoad = {},
): Promise<SchemaGraph> {
    const dialect = sqlFamily(engine);
    const total = await read(schemaCountQuery(dialect), 30).then(
        ({ rows }) => Number(rows[0]?.[0] ?? NaN),
        () => NaN,
    );
    const known = Number.isFinite(total) ? total : null;
    onProgress?.({ tables: 0, total: known });

    // Keyed by table, so one created mid-load cannot shift a page into repeating another.
    const found = new Map<string, unknown[]>();
    let size = SCHEMA_PAGE_TABLES;
    let offset = 0;
    let incomplete = false;
    while (!cancelled?.()) {
        const { rows, truncated } = await read(schemaGraphQuery(dialect, offset, size), 30);
        for (const row of rows) found.set(tableId(optional(row[0]), text(row[1])), row);
        offset += rows.length;
        onProgress?.({ tables: found.size, total: known === null ? null : Math.max(known, found.size) });
        // A short page is the last one, unless the byte cap cut it: then the rest follows in smaller pages.
        if (rows.length < size && !truncated) break;
        if (!rows.length) {
            // Not even one table fits in a reply.
            incomplete = true;
            break;
        }
        if (truncated) size = rows.length;
    }
    return parseSchemaGraph(dialect, [...found.values()], incomplete);
}

/** The seed tables, and with `related` their direct foreign key neighbours, with the relations among those shown. */
export function scopedGraph(graph: SchemaGraph, seeds: Set<string>, related: boolean): SchemaGraph {
    const kept = new Set(seeds);
    if (related) {
        for (const { child, parent } of graph.relations) {
            if (seeds.has(child)) kept.add(parent);
            if (seeds.has(parent)) kept.add(child);
        }
    }
    return {
        ...graph,
        tables: graph.tables.filter((table) => kept.has(table.id)),
        relations: graph.relations.filter((relation) => kept.has(relation.child) && kept.has(relation.parent)),
    };
}
