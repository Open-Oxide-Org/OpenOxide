/** Read-only metadata lookups behind the studio's Structure view. */
import { redisArgument, type StudioEngine, type StudioItem, sqlFamily, sqlString } from './studioCompletion';

export interface StudioRows {
    columns: string[];
    rows: unknown[][];
    truncated?: boolean;
}

export type StudioRead = (query: string, timeoutSecs?: number) => Promise<StudioRows>;

export type ColumnKey = 'PK' | 'UNI' | 'MUL';

export interface ColumnInfo {
    name: string;
    type: string;
    nullable: boolean;
    default: string | null;
    extra: string[];
    key: ColumnKey | null;
}

export interface IndexInfo {
    name: string;
    unique: boolean;
    primary: boolean;
    /** Covers only some rows, or is not valid, so it cannot vouch that a value is unique. */
    partial?: boolean;
    columns: string[];
    method: string;
}

export interface ForeignKeyInfo {
    constraint: string;
    columns: string[];
    target: { schema: string | null; name: string };
    targetColumns: string[];
    onUpdate: string;
    onDelete: string;
}

/** A part of the structure the database may refuse without spoiling the rest. */
export type Section<T> = { data: T; error?: never } | { data?: never; error: string };

export interface SqlStructure {
    kind: 'sql';
    badges: string[];
    columns: Section<ColumnInfo[]>;
    indexes: Section<IndexInfo[]>;
    foreignKeys: Section<ForeignKeyInfo[]>;
    ddl: Section<string>;
}

export interface MongoStructure {
    kind: 'mongodb';
    badges: string[];
    fields: Section<{ name: string; types: string[]; present: number; sampled: number }[]>;
    indexes: Section<IndexInfo[]>;
}

export interface RedisStructure {
    kind: 'redis';
    badges: string[];
    facts: { label: string; value: string }[];
}

export type Structure = SqlStructure | MongoStructure | RedisStructure;

const formatter = new Intl.NumberFormat();
/** Above this many estimated rows, counting them is no longer cheap. */
const COUNT_LIMIT = 1_000_000;
const COUNT_TIMEOUT_SECS = 3;

/** Drivers answer with scalars; anything else prints as JSON. */
const text = (value: unknown) =>
    value === null || value === undefined ? '' : typeof value === 'string' ? value : JSON.stringify(value);
const optional = (value: unknown) => (value === null || value === undefined ? null : text(value));

async function section<T>(work: Promise<T>): Promise<Section<T>> {
    try {
        return { data: await work };
    } catch (failure) {
        return { error: failure instanceof Error ? failure.message : 'The lookup failed.' };
    }
}

function bytes(value: unknown): string | null {
    let size = Number(value);
    if (value === null || value === undefined || !Number.isFinite(size) || size < 0) return null;
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let unit = 0;
    for (; size >= 1024 && unit < units.length - 1; unit++) size /= 1024;
    return `${size.toFixed(unit && size < 10 ? 1 : 0)} ${units[unit]}`;
}

const rowsBadge = (count: number, exact: boolean) =>
    `${exact ? '' : '~'}${formatter.format(count)} ${count === 1 && exact ? 'row' : 'rows'}`;

/** Counts exactly when that is cheap, else falls back to the engine's estimate. */
async function rowCount(read: StudioRead, table: string, estimate: number | null): Promise<string | null> {
    const fallback = estimate !== null && estimate >= 0 ? rowsBadge(estimate, false) : null;
    if (estimate !== null && estimate > COUNT_LIMIT) return fallback;
    try {
        const { rows } = await read(`SELECT COUNT(*) FROM ${table}`, COUNT_TIMEOUT_SECS);
        return rowsBadge(Number(rows[0][0]), true);
    } catch {
        return fallback;
    }
}

/** Rows that repeat a name, one per member column, folded into one entry each. */
export function grouped<T>(
    rows: unknown[][],
    create: (row: unknown[]) => T,
    add: (entry: T, row: unknown[]) => void,
): T[] {
    const entries = new Map<string, T>();
    for (const row of rows) {
        const name = text(row[0]);
        const entry = entries.get(name) ?? create(row);
        entries.set(name, entry);
        add(entry, row);
    }
    return [...entries.values()];
}

/** PostgreSQL and SQLite report no key marker on columns, so the indexes supply it. */
export function markKeys(columns: ColumnInfo[], indexes: IndexInfo[] = []) {
    for (const column of columns) {
        const covering = indexes.filter((index) => index.columns[0] === column.name);
        if (indexes.some((index) => index.primary && index.columns.includes(column.name))) column.key = 'PK';
        else if (covering.some((index) => index.unique && index.columns.length === 1)) column.key = 'UNI';
        else if (covering.length) column.key = 'MUL';
    }
}

async function mysqlStructure(read: StudioRead, item: StudioItem): Promise<SqlStructure> {
    const quote = (name: string) => `\`${name.replaceAll('`', '``')}\``;
    const string = (value: string) => sqlString(value, 'mysql');
    const schema = item.schema ? string(item.schema) : 'DATABASE()';
    const table = item.schema ? `${quote(item.schema)}.${quote(item.name)}` : quote(item.name);
    const where = `table_schema = ${schema} AND table_name = ${string(item.name)}`;

    const [columns, indexes, foreignKeys, ddl, stats] = await Promise.all([
        section(
            read(
                'SELECT column_name, column_type, is_nullable, column_default, extra, column_comment, column_key ' +
                    `FROM information_schema.columns WHERE ${where} ORDER BY ordinal_position`,
            ).then(({ rows }) =>
                rows.map(([name, type, nullable, fallback, extra, comment, key]): ColumnInfo => ({
                    name: text(name),
                    type: text(type),
                    nullable: text(nullable) === 'YES',
                    default: optional(fallback),
                    extra: [text(extra), text(comment)].filter(Boolean),
                    key: key === 'PRI' ? 'PK' : key === 'UNI' || key === 'MUL' ? key : null,
                })),
            ),
        ),
        section(
            read(
                'SELECT index_name, non_unique, column_name, index_type, sub_part ' +
                    `FROM information_schema.statistics WHERE ${where} ORDER BY index_name, seq_in_index`,
            ).then(({ rows }) =>
                grouped<IndexInfo>(
                    rows,
                    ([name, nonUnique, , method]) => ({
                        name: text(name),
                        unique: Number(nonUnique) === 0,
                        primary: name === 'PRIMARY',
                        columns: [],
                        method: text(method),
                    }),
                    (index, [, , column, , prefix]) =>
                        index.columns.push(
                            column === null ? '(expression)' : `${text(column)}${prefix ? `(${text(prefix)})` : ''}`,
                        ),
                ),
            ),
        ),
        section(
            read(
                'SELECT k.constraint_name, k.column_name, k.referenced_table_schema, k.referenced_table_name, ' +
                    'k.referenced_column_name, r.update_rule, r.delete_rule FROM information_schema.key_column_usage k ' +
                    'JOIN information_schema.referential_constraints r ON r.constraint_schema = k.constraint_schema ' +
                    'AND r.constraint_name = k.constraint_name AND r.table_name = k.table_name ' +
                    `WHERE k.table_schema = ${schema} AND k.table_name = ${string(item.name)} ` +
                    'AND k.referenced_table_name IS NOT NULL ORDER BY k.constraint_name, k.ordinal_position',
            ).then(({ rows }) => foreignKeyRows(rows)),
        ),
        // Views answer with their CREATE VIEW in the same position.
        section(read(`SHOW CREATE TABLE ${table}`).then(({ rows }) => text(rows[0]?.[1]))),
        section(
            read(
                'SELECT engine, table_collation, data_length + index_length, table_rows, table_type ' +
                    `FROM information_schema.tables WHERE ${where}`,
            ),
        ),
    ]);

    const [engine, collation, size, estimate, type] = stats.data?.rows[0] ?? [];
    const view = text(type).includes('VIEW');
    const count = view ? null : await rowCount(read, table, estimate == null ? null : Number(estimate));
    const badges = [view ? 'View' : null, count, view ? null : bytes(size), optional(engine), optional(collation)];
    return { kind: 'sql', badges: badges.filter((badge) => badge !== null), columns, indexes, foreignKeys, ddl };
}

/** Rows of constraint, column, target schema, target table, target column, on update, on delete. */
export function foreignKeyRows(rows: unknown[][]): ForeignKeyInfo[] {
    return grouped<ForeignKeyInfo>(
        rows,
        ([constraint, , schema, name, , onUpdate, onDelete]) => ({
            constraint: text(constraint),
            columns: [],
            target: { schema: optional(schema), name: text(name) },
            targetColumns: [],
            onUpdate: text(onUpdate),
            onDelete: text(onDelete),
        }),
        (key, [, column, , , target]) => {
            key.columns.push(text(column));
            if (target !== null) key.targetColumns.push(text(target));
        },
    );
}

export const PG_ACTIONS: Record<string, string> = {
    a: 'NO ACTION',
    r: 'RESTRICT',
    c: 'CASCADE',
    n: 'SET NULL',
    d: 'SET DEFAULT',
};

async function postgresStructure(read: StudioRead, item: StudioItem): Promise<SqlStructure> {
    const quote = (name: string) => `"${name.replaceAll('"', '""')}"`;
    const string = (value: string) => sqlString(value, 'postgres');
    const schema = item.schema ?? 'public';
    const table = `${quote(schema)}.${quote(item.name)}`;
    const where = `n.nspname = ${string(schema)} AND c.relname = ${string(item.name)}`;
    const relation = 'pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace';

    const [columns, indexes, foreignKeys, stats, constraints, definitions] = await Promise.all([
        section(
            read(
                'SELECT a.attname, pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull, ' +
                    'pg_catalog.pg_get_expr(d.adbin, d.adrelid), a.attidentity, a.attgenerated, ' +
                    `pg_catalog.col_description(c.oid, a.attnum) FROM ${relation} ` +
                    'JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid ' +
                    'LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid = c.oid AND d.adnum = a.attnum ' +
                    `WHERE ${where} AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum`,
            ).then(({ rows }) =>
                rows.map(([name, type, notNull, fallback, identity, generated, comment]): ColumnInfo => {
                    const computed = text(generated) === 's';
                    return {
                        name: text(name),
                        type: text(type),
                        nullable: notNull !== true,
                        default: computed ? null : optional(fallback),
                        extra: [
                            identity === 'a' ? 'identity always' : identity === 'd' ? 'identity by default' : '',
                            computed ? `generated: ${text(fallback)}` : '',
                            text(comment),
                        ].filter(Boolean),
                        key: null,
                    };
                }),
            ),
        ),
        section(
            read(
                'SELECT i.relname, x.indisunique, x.indisprimary, m.amname, ' +
                    'pg_catalog.pg_get_indexdef(x.indexrelid, k.n, true), ' +
                    'x.indpred IS NOT NULL OR NOT x.indisvalid ' +
                    `FROM ${relation} JOIN pg_catalog.pg_index x ON x.indrelid = c.oid ` +
                    'JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid JOIN pg_catalog.pg_am m ON m.oid = i.relam ' +
                    'CROSS JOIN LATERAL generate_series(1, x.indnatts) AS k(n) ' +
                    `WHERE ${where} ORDER BY i.relname, k.n`,
            ).then(({ rows }) =>
                grouped<IndexInfo>(
                    rows,
                    ([name, unique, primary, method, , partial]) => ({
                        name: text(name),
                        unique: unique === true,
                        primary: primary === true,
                        partial: partial === true,
                        columns: [],
                        method: text(method).toUpperCase(),
                    }),
                    (index, row) => index.columns.push(text(row[4]).replace(/^"(.*)"$/, '$1')),
                ),
            ),
        ),
        section(
            read(
                'SELECT f.conname, a.attname, fn.nspname, ft.relname, fa.attname, f.confupdtype, f.confdeltype ' +
                    `FROM ${relation} JOIN pg_catalog.pg_constraint f ON f.conrelid = c.oid AND f.contype = 'f' ` +
                    'JOIN pg_catalog.pg_class ft ON ft.oid = f.confrelid ' +
                    'JOIN pg_catalog.pg_namespace fn ON fn.oid = ft.relnamespace ' +
                    'CROSS JOIN LATERAL unnest(f.conkey, f.confkey) WITH ORDINALITY AS k(col, ref, n) ' +
                    'JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.col ' +
                    'JOIN pg_catalog.pg_attribute fa ON fa.attrelid = ft.oid AND fa.attnum = k.ref ' +
                    `WHERE ${where} ORDER BY f.conname, k.n`,
            ).then(({ rows }) =>
                foreignKeyRows(rows).map((key) => ({
                    ...key,
                    onUpdate: PG_ACTIONS[key.onUpdate] ?? key.onUpdate,
                    onDelete: PG_ACTIONS[key.onDelete] ?? key.onDelete,
                })),
            ),
        ),
        section(
            read(
                'SELECT c.relkind, pg_catalog.pg_total_relation_size(c.oid), c.reltuples, ' +
                    `CASE WHEN c.relkind IN ('v', 'm') THEN pg_catalog.pg_get_viewdef(c.oid, true) END ` +
                    `FROM ${relation} WHERE ${where}`,
            ),
        ),
        section(
            read(
                'SELECT f.conname, pg_catalog.pg_get_constraintdef(f.oid, true) ' +
                    `FROM ${relation} JOIN pg_catalog.pg_constraint f ON f.conrelid = c.oid ` +
                    `WHERE ${where} AND f.contype <> 'n' ORDER BY f.contype <> 'p', f.conname`,
            ),
        ),
        section(
            read(
                'SELECT i.relname, pg_catalog.pg_get_indexdef(x.indexrelid) ' +
                    `FROM ${relation} JOIN pg_catalog.pg_index x ON x.indrelid = c.oid ` +
                    'JOIN pg_catalog.pg_class i ON i.oid = x.indexrelid ' +
                    `WHERE ${where} ORDER BY i.relname`,
            ),
        ),
    ]);

    if (columns.data) markKeys(columns.data, indexes.data);
    const [relkind, size, estimate, view] = stats.data?.rows[0] ?? [];
    const isView = relkind === 'v' || relkind === 'm';
    const count = isView ? null : await rowCount(read, table, estimate == null ? null : Number(estimate));

    // PostgreSQL has no SHOW CREATE, so the statement is put back together from the catalog.
    const rebuild = (): Section<string> => {
        const failed = columns.error ?? stats.error ?? constraints.error ?? definitions.error;
        if (failed) return { error: failed };
        if (isView) {
            const kind = relkind === 'm' ? 'MATERIALIZED VIEW' : 'VIEW';
            return { data: `CREATE ${kind} ${table} AS\n${text(view)}` };
        }
        const constrained = new Set(constraints.data?.rows.map(([name]) => text(name)));
        const lines = (columns.data ?? []).map((column) => {
            const [first] = column.extra;
            const clause = first?.startsWith('identity')
                ? ` GENERATED ${first === 'identity always' ? 'ALWAYS' : 'BY DEFAULT'} AS IDENTITY`
                : first?.startsWith('generated: ')
                  ? ` GENERATED ALWAYS AS (${first.slice('generated: '.length)}) STORED`
                  : column.default !== null
                    ? ` DEFAULT ${column.default}`
                    : '';
            return `    ${quote(column.name)} ${column.type}${column.nullable ? '' : ' NOT NULL'}${clause}`;
        });
        for (const [name, definition] of constraints.data?.rows ?? []) {
            lines.push(`    CONSTRAINT ${quote(text(name))} ${text(definition)}`);
        }
        const extra = (definitions.data?.rows ?? [])
            .filter(([name]) => !constrained.has(text(name)))
            .map(([, definition]) => `${text(definition)};`);
        return { data: [`CREATE TABLE ${table} (\n${lines.join(',\n')}\n);`, ...extra].join('\n\n') };
    };

    const badges = [isView ? 'View' : null, count, isView ? null : bytes(size)];
    return {
        kind: 'sql',
        badges: badges.filter((badge) => badge !== null),
        columns,
        indexes,
        foreignKeys,
        ddl: rebuild(),
    };
}

async function libsqlStructure(read: StudioRead, item: StudioItem): Promise<SqlStructure> {
    const table = `"${item.name.replaceAll('"', '""')}"`;
    const name = sqlString(item.name, 'libsql');

    const [columns, indexes, foreignKeys, definitions] = await Promise.all([
        section(
            read(
                `SELECT name, type, "notnull", dflt_value, pk, hidden FROM pragma_table_xinfo(${name}) ORDER BY cid`,
            ).then(({ rows }) =>
                rows.map(([column, type, notNull, fallback, primary, hidden]): ColumnInfo => ({
                    name: text(column),
                    type: text(type),
                    nullable: Number(notNull) === 0,
                    default: optional(fallback),
                    extra: Number(hidden) >= 2 ? ['generated'] : [],
                    key: Number(primary) > 0 ? 'PK' : null,
                })),
            ),
        ),
        section(
            read(
                'SELECT l.name, l."unique", l.origin, x.name, l.partial ' +
                    `FROM pragma_index_list(${name}) AS l, pragma_index_info(l.name) AS x ORDER BY l.name, x.seqno`,
            ).then(({ rows }) =>
                grouped<IndexInfo>(
                    rows,
                    ([index, unique, origin, , partial]) => ({
                        name: text(index),
                        unique: Number(unique) === 1,
                        primary: origin === 'pk',
                        partial: Number(partial) === 1,
                        columns: [],
                        method: 'BTREE',
                    }),
                    (index, row) => index.columns.push(row[3] === null ? '(expression)' : text(row[3])),
                ),
            ),
        ),
        section(
            read(
                `SELECT id, "from", NULL, "table", "to", on_update, on_delete FROM pragma_foreign_key_list(${name}) ` +
                    'ORDER BY id, seq',
            ).then(({ rows }) =>
                foreignKeyRows(rows).map((key) => ({ ...key, constraint: `foreign key ${key.constraint}` })),
            ),
        ),
        section(
            read(
                `SELECT type, sql FROM sqlite_master WHERE tbl_name = ${name} AND sql IS NOT NULL ` +
                    `ORDER BY type NOT IN ('table', 'view'), name`,
            ),
        ),
    ]);

    if (columns.data) {
        const primary = columns.data.filter((column) => column.key === 'PK');
        markKeys(columns.data, indexes.data);
        for (const column of primary) column.key = 'PK';
    }
    const view = definitions.data?.rows[0]?.[0] === 'view';
    const count = view ? null : await rowCount(read, table, null);
    const ddl: Section<string> = definitions.data
        ? { data: definitions.data.rows.map(([, sql]) => `${text(sql)};`).join('\n\n') }
        : { error: definitions.error };
    const badges = [view ? 'View' : null, count].filter((badge) => badge !== null);
    return { kind: 'sql', badges, columns, indexes, foreignKeys, ddl };
}

function bsonType(value: unknown): string {
    if (Array.isArray(value)) return 'array';
    if (typeof value === 'number') return Number.isInteger(value) ? 'int' : 'double';
    if (typeof value === 'string') {
        if (/^[0-9a-f]{24}$/.test(value)) return 'objectId';
        return /^\d{4}-\d\d-\d\dT\d\d:\d\d/.test(value) ? 'date' : 'string';
    }
    return typeof value;
}

async function mongoStructure(read: StudioRead, item: StudioItem): Promise<MongoStructure> {
    const database = item.schema ? { $db: item.schema } : {};
    const command = (body: object) => read(JSON.stringify({ ...body, ...database }));
    const field = ({ columns }: StudioRows, row: unknown[], name: string) => row[columns.indexOf(name)];

    const [fields, indexes, stats] = await Promise.all([
        section(
            command({ find: item.name, limit: 50 }).then(({ columns, rows }) =>
                columns.map((name, index) => {
                    // A missing field and an explicit null both arrive as null.
                    const values = rows.map((row) => row[index]).filter((value) => value !== null);
                    const types = [...new Set(values.map(bsonType))];
                    return {
                        name,
                        types: types.length ? types : ['null'],
                        present: values.length,
                        sampled: rows.length,
                    };
                }),
            ),
        ),
        section(
            command({ listIndexes: item.name }).then((result) =>
                result.rows.map((row): IndexInfo => {
                    const name = text(field(result, row, 'name'));
                    const key = Object.entries((field(result, row, 'key') ?? {}) as Record<string, unknown>);
                    return {
                        name,
                        unique: name === '_id_' || field(result, row, 'unique') === true,
                        primary: name === '_id_',
                        columns: key.map(
                            ([column, order]) => `${column} ${order === -1 ? '↓' : order === 1 ? '↑' : text(order)}`,
                        ),
                        method: text(key.find(([, order]) => typeof order === 'string')?.[1]) || 'B-tree',
                    };
                }),
            ),
        ),
        section(command({ collStats: item.name })),
    ]);

    const result = stats.data;
    const badges = result?.rows[0]
        ? [
              `${formatter.format(Number(field(result, result.rows[0], 'count') ?? 0))} documents`,
              bytes(field(result, result.rows[0], 'size')),
          ].filter((badge) => badge !== null)
        : [];
    return { kind: 'mongodb', badges, fields, indexes };
}

const REDIS_LENGTHS: Record<string, [command: string, label: string]> = {
    string: ['STRLEN', 'Length (bytes)'],
    hash: ['HLEN', 'Fields'],
    list: ['LLEN', 'Elements'],
    set: ['SCARD', 'Members'],
    zset: ['ZCARD', 'Members'],
    stream: ['XLEN', 'Entries'],
};

async function redisStructure(read: StudioRead, item: StudioItem): Promise<RedisStructure> {
    const key = redisArgument(item.name);
    const value = (command: string) => read(command).then(({ rows }) => rows[0]?.[0]);
    const [type, ttl] = await Promise.all([value(`TYPE ${key}`).then(text), value(`TTL ${key}`).then(Number)]);
    if (type === 'none') throw new Error('This key no longer exists.');
    const length = REDIS_LENGTHS[type];
    const [size, memory, encoding] = await Promise.all([
        length ? section(value(`${length[0]} ${key}`)) : null,
        // Managed servers may refuse the introspection commands.
        section(value(`MEMORY USAGE ${key}`)),
        section(value(`OBJECT ENCODING ${key}`)),
    ]);
    const facts = [
        { label: 'Type', value: type },
        { label: 'TTL', value: ttl < 0 ? 'No expiry' : `${formatter.format(ttl)} s` },
        ...(length && size?.data != null ? [{ label: length[1], value: formatter.format(Number(size.data)) }] : []),
        ...(memory.data != null ? [{ label: 'Memory', value: bytes(memory.data) ?? text(memory.data) }] : []),
        ...(encoding.data != null ? [{ label: 'Encoding', value: text(encoding.data) }] : []),
    ];
    return { kind: 'redis', badges: [], facts };
}

export function loadStructure(engine: StudioEngine, item: StudioItem, read: StudioRead): Promise<Structure> {
    if (engine === 'mongodb') return mongoStructure(read, item);
    if (engine === 'redis') return redisStructure(read, item);
    const loaders = { mysql: mysqlStructure, postgres: postgresStructure, libsql: libsqlStructure };
    return loaders[sqlFamily(engine)](read, item);
}
