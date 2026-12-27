/** The SQL behind the Data grid: filtering, sorting and saving staged edits. */
import { type SqlFamily, sqlString, type StudioItem } from '../../../lib/studioCompletion';
import type { ColumnInfo, SqlStructure } from '../../../lib/studioStructure';
import { columnKind } from './validate';

export const FILTER_OPERATORS = [
    'contains',
    '=',
    '!=',
    'not contains',
    'starts with',
    'ends with',
    'in',
    '>',
    '>=',
    '<',
    '<=',
    'is true',
    'is false',
    'IS NULL',
    'IS NOT NULL',
] as const;
export type FilterOperator = (typeof FILTER_OPERATORS)[number];

export interface Filter {
    column: string;
    operator: FilterOperator;
    value: string;
}

export interface Sort {
    column: string;
    direction: 'asc' | 'desc';
}

const VALUELESS: FilterOperator[] = ['is true', 'is false', 'IS NULL', 'IS NOT NULL'];
export const takesValue = (operator: FilterOperator) => !VALUELESS.includes(operator);

/** The operators that mean something for a column of this type, the default first. */
export function operatorsFor(type: string): FilterOperator[] {
    const absent: FilterOperator[] = ['IS NULL', 'IS NOT NULL'];
    switch (columnKind(type)) {
        case 'integer':
        case 'decimal':
        case 'date':
        case 'time':
        case 'datetime':
            return ['=', '!=', '>', '>=', '<', '<=', 'in', ...absent];
        case 'boolean':
            return ['is true', 'is false', ...absent];
        case 'uuid':
            return ['=', '!=', 'contains', 'in', ...absent];
        case 'json':
            return ['contains', ...absent];
        default:
            return ['contains', '=', '!=', 'not contains', 'starts with', 'ends with', 'in', ...absent];
    }
}

/** The values of an `in` condition. */
export const listValues = (value: string) =>
    value
        .split(',')
        .map((entry) => entry.trim())
        .filter(Boolean);

/** The condition that keeps, or drops, rows with this cell's value; `null` where none says so. */
export function filterFor(column: string, type: string, value: unknown, exclude: boolean): Filter | null {
    if (value === null || value === undefined) {
        return { column, operator: exclude ? 'IS NOT NULL' : 'IS NULL', value: '' };
    }
    const text = typeof value === 'string' ? value : JSON.stringify(value);
    const operators = operatorsFor(type);
    if (operators.includes('is true')) {
        const truth = /^(t|true|1)$/i.test(text) !== exclude;
        return { column, operator: truth ? 'is true' : 'is false', value: '' };
    }
    if (operators.includes('=')) return { column, operator: exclude ? '!=' : '=', value: text };
    return exclude ? null : { column, operator: 'contains', value: text };
}

export interface TableColumn {
    name: string;
    type: string;
    nullable: boolean;
    /** `null` when the column can be edited, else why not. */
    locked: string | null;
    /** What a new row gets when the column is left alone. */
    blank: 'default' | 'auto' | 'null' | 'required';
    /** The only values an enum takes. */
    options?: string[];
}

export interface TableMeta {
    columns: TableColumn[];
    /** The columns that tell one row from another; empty when nothing does. */
    identity: string[];
    view: boolean;
}

const BINARY = /blob|binary|bytea|^bit\b/i;
const NUMERIC = /^(tinyint|smallint|mediumint|int|integer|bigint|serial|bigserial|decimal|numeric|real|double|float)/i;
const NUMBER = /^-?(\d+(\.\d+)?|\.\d+)([eE][+-]?\d+)?$/;

const enumOptions = (type: string) =>
    /^enum\(/i.test(type)
        ? [...type.matchAll(/'((?:[^']|'')*)'/g)].map((match) => match[1].replaceAll("''", "'"))
        : undefined;

function blankKind(column: ColumnInfo, engine: SqlFamily, primary: string[]): TableColumn['blank'] {
    const numbered = column.extra.some((note) => /auto_increment|identity|^generated/i.test(note));
    // SQLite numbers a lone `INTEGER PRIMARY KEY` itself.
    const rowid =
        engine === 'libsql' && primary.length === 1 && primary[0] === column.name && /^integer$/i.test(column.type);
    if (numbered || rowid || /^nextval\(/i.test(column.default ?? '')) return 'auto';
    // MariaDB spells an absent default as the text NULL.
    if (column.default !== null && !(column.nullable && column.default === 'NULL')) return 'default';
    return column.nullable ? 'null' : 'required';
}

/** The columns and row identity of a table: its primary key, else a unique index over required columns. */
export function tableMeta(structure: SqlStructure, engine: SqlFamily): TableMeta | null {
    const columns = structure.columns.data;
    if (!columns) return null;
    const known = new Map(columns.map((column) => [column.name, column]));
    const usable = (names: string[]) =>
        names.length > 0 && names.every((name) => known.has(name) && !BINARY.test(known.get(name)?.type ?? ''));

    const indexes = structure.indexes.data ?? [];
    const primary = indexes.find((index) => index.primary)?.columns;
    const unique = indexes.find(
        (index) =>
            index.unique &&
            !index.partial &&
            usable(index.columns) &&
            index.columns.every((name) => !known.get(name)?.nullable),
    )?.columns;
    // SQLite's `INTEGER PRIMARY KEY` has no index of its own, so the column markers come second.
    const marked = columns.filter((column) => column.key === 'PK').map((column) => column.name);
    const identity = [primary, marked, unique].find((names) => names && usable(names)) ?? [];

    return {
        columns: columns.map((column) => ({
            name: column.name,
            type: column.type,
            nullable: column.nullable,
            locked: column.extra.some((note) => /generated(?!_)|identity always/i.test(note))
                ? 'Generated by the database'
                : BINARY.test(column.type)
                  ? 'Binary values cannot be edited here'
                  : null,
            blank: blankKind(column, engine, marked),
            options: enumOptions(column.type),
        })),
        identity,
        view: structure.badges.includes('View'),
    };
}

export function quoteName(name: string, engine: SqlFamily): string {
    const mark = engine === 'mysql' ? '`' : '"';
    return `${mark}${name.replaceAll(mark, mark + mark)}${mark}`;
}

export const tableName = (item: StudioItem, engine: SqlFamily) =>
    item.schema ? `${quoteName(item.schema, engine)}.${quoteName(item.name, engine)}` : quoteName(item.name, engine);

/** `type` is the column's, when known: numbers stay bare so large integers compare exactly. */
export function literal(value: unknown, engine: SqlFamily, type = ''): string {
    if (value === null || value === undefined) return 'NULL';
    if (typeof value === 'number') return String(value);
    if (typeof value === 'boolean') return value ? 'TRUE' : 'FALSE';
    const text = typeof value === 'string' ? value : JSON.stringify(value);
    if (NUMERIC.test(type) && NUMBER.test(text)) return text;
    return sqlString(text, engine);
}

function condition({ column, operator, value }: Filter, engine: SqlFamily, type: string): string {
    const name = quoteName(column, engine);
    if (operator === 'is true') return `${name} = TRUE`;
    if (operator === 'is false') return `${name} = FALSE`;
    if (!takesValue(operator)) return `${name} ${operator}`;
    if (operator === 'in') {
        const entries = listValues(value).map((entry) => literal(entry, engine, type));
        return entries.length ? `${name} IN (${entries.join(', ')})` : '1 = 0';
    }
    if (['contains', 'not contains', 'starts with', 'ends with'].includes(operator)) {
        // `!` escapes the wildcards, which a backslash cannot do the same way on every engine.
        const escaped = value.replace(/[!%_]/g, '!$&');
        const head = operator === 'starts with' ? '' : '%';
        const tail = operator === 'ends with' ? '' : '%';
        const pattern = sqlString(`${head}${escaped}${tail}`, engine);
        const cast = `CAST(${name} AS ${engine === 'mysql' ? 'CHAR' : 'TEXT'})`;
        const not = operator === 'not contains' ? 'NOT ' : '';
        return `${cast} ${not}${engine === 'postgres' ? 'ILIKE' : 'LIKE'} ${pattern} ESCAPE '!'`;
    }
    return `${name} ${operator === '!=' ? '<>' : operator} ${literal(value, engine, type)}`;
}

export function selectQuery(
    item: StudioItem,
    engine: SqlFamily,
    {
        filters,
        sort,
        meta,
        limit,
        orderBy = [],
    }: {
        filters: Filter[];
        sort: Sort | null;
        meta: TableMeta | null;
        limit: number;
        /** Columns to order by while no sort is asked for. */
        orderBy?: string[];
    },
): string {
    const typeOf = (name: string) => meta?.columns.find((column) => column.name === name)?.type ?? '';
    const order = sort
        ? `${quoteName(sort.column, engine)} ${sort.direction.toUpperCase()}`
        : orderBy.map((column) => quoteName(column, engine)).join(', ');
    return [
        `SELECT * FROM ${tableName(item, engine)}`,
        filters.length &&
            `WHERE ${filters.map((filter) => condition(filter, engine, typeOf(filter.column))).join(' AND ')}`,
        order && `ORDER BY ${order}`,
        `LIMIT ${limit};`,
    ]
        .filter(Boolean)
        .join(' ');
}

/** The labels of a PostgreSQL table's enum columns, which its type names do not carry. */
export function enumQuery(item: StudioItem): string {
    const schema = item.schema ? sqlString(item.schema, 'postgres') : 'current_schema()';
    return (
        'SELECT a.attname, e.enumlabel FROM pg_catalog.pg_class c ' +
        'JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace ' +
        'JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid ' +
        'JOIN pg_catalog.pg_enum e ON e.enumtypid = a.atttypid ' +
        `WHERE n.nspname = ${schema} AND c.relname = ${sqlString(item.name, 'postgres')} ` +
        'ORDER BY a.attnum, e.enumsortorder'
    );
}

/** What was typed, `null` for SQL NULL; a column left out of a new row takes its default. */
export type CellEdits = Record<string, string | null>;

export interface RowChange {
    /** The row's identity values as they were read. */
    where: Record<string, unknown>;
    values: CellEdits;
    /** The edited columns as they were read, so a save never overwrites someone else's change. */
    original: Record<string, unknown>;
    deleted: boolean;
}

export interface TableChanges {
    rows: Record<string, RowChange>;
    inserts: { id: number; values: CellEdits }[];
}

export const changeCount = (changes: TableChanges) => Object.keys(changes.rows).length + changes.inserts.length;

const isJson = (text: string) => {
    try {
        JSON.parse(text);
        return true;
    } catch {
        return false;
    }
};

/** A condition that holds while a column still has the value read; `null` where equality proves nothing. */
function unchanged(column: string, value: unknown, engine: SqlFamily, type: string): string | null {
    const name = quoteName(column, engine);
    if (value === null || value === undefined) return `${name} IS NULL`;
    if (/^json/i.test(type) && engine !== 'libsql') {
        // Raw text stays as it is; a JSON string arrives unquoted and needs its quotes back.
        const json = sqlString(typeof value === 'string' && isJson(value) ? value : JSON.stringify(value), engine);
        return engine === 'mysql' ? `${name} = CAST(${json} AS JSON)` : `CAST(${name} AS jsonb) = ${json}`;
    }
    if (engine === 'postgres') {
        if (typeof value === 'boolean') return `${name} = ${literal(value, engine)}`;
        // Quoted, so the server reads it as the column's own type.
        const text = sqlString(typeof value === 'string' ? value : JSON.stringify(value), engine);
        // These have no equality, or one that means something else.
        return /^(xml|point|line|lseg|box|path|polygon|circle)\b/i.test(type)
            ? `CAST(${name} AS TEXT) = ${text}`
            : `${name} = ${text}`;
    }
    if (engine === 'mysql') {
        // A single-precision float never equals its decimal text.
        if (/^float/i.test(type)) return null;
        // Collations ignore case and trailing spaces, which would hide a change.
        if (/char|text|enum|^set/i.test(type)) {
            return `CAST(${name} AS BINARY) = CAST(${literal(value, engine)} AS BINARY)`;
        }
    }
    return `${name} = ${literal(value, engine, type)}`;
}

/**
 * Fails the transaction unless the write before it touched exactly as many rows as expected. PostgreSQL wraps the write
 * itself; the others ask for its row count and provoke an error.
 */
function expectRows(write: string, engine: SqlFamily, rows = 1): string[] {
    if (engine === 'postgres') {
        return [
            `WITH changed AS (${write} RETURNING 1) ` +
                `SELECT CAST(CASE WHEN count(*) = ${rows} THEN '1' ELSE 'row conflict' END AS integer) FROM changed;`,
        ];
    }
    const check =
        engine === 'mysql'
            ? `SELECT IF(ROW_COUNT() = ${rows}, 1, (SELECT 1 UNION SELECT 2));`
            : `SELECT CASE WHEN changes() = ${rows} THEN 1 ELSE abs(-9223372036854775808) END;`;
    return [`${write};`, check];
}

export interface Statement {
    sql: string;
    /** Which change it belongs to, counted from 1; the first of them when it covers several. */
    change: number;
    /** How many changes it covers. */
    covers: number;
    /** The grid row it writes: an identity key or a draft's id; absent when it covers several. */
    row?: string;
    /** The column, when it writes only one. */
    column?: string;
}

export const draftRow = (id: number) => `new-${id}`;

/**
 * The statements for the changed rows. Deletes go first, so they free unique values for what follows,
 * and share one statement, so a whole page of them fits in a single save.
 */
export function changeStatements(
    changes: TableChanges,
    item: StudioItem,
    engine: SqlFamily,
    meta: TableMeta,
): Statement[] {
    const table = tableName(item, engine);
    const types = new Map(meta.columns.map((column) => [column.name, column.type]));
    const value = (column: string, entry: unknown) => literal(entry, engine, types.get(column));
    const match = (where: Record<string, unknown>) =>
        Object.entries(where).map(([column, entry]) => `${quoteName(column, engine)} = ${value(column, entry)}`);

    const entries = Object.entries(changes.rows);
    const gone = entries.filter(([, row]) => row.deleted);
    const matches = gone.map(([, row]) => match(row.where).join(' AND '));
    const condition = matches.length === 1 ? matches[0] : matches.map((row) => `(${row})`).join(' OR ');
    const only = (values: CellEdits) => (Object.keys(values).length === 1 ? Object.keys(values)[0] : undefined);
    const writes = [
        ...(gone.length
            ? [
                  {
                      covers: gone.length,
                      row: gone.length === 1 ? gone[0][0] : undefined,
                      column: undefined,
                      sql: expectRows(`DELETE FROM ${table} WHERE ${condition}`, engine, gone.length),
                  },
              ]
            : []),
        ...entries
            .filter(([, row]) => !row.deleted)
            .map(([key, row]) => {
                const set = Object.entries(row.values)
                    .map(([column, entry]) => `${quoteName(column, engine)} = ${value(column, entry)}`)
                    .join(', ');
                const guards = Object.entries(row.original)
                    // The identity already pins these.
                    .filter(([column]) => !(column in row.where))
                    .map(([column, entry]) => unchanged(column, entry, engine, types.get(column) ?? ''))
                    .filter((guard) => guard !== null);
                const where = [...match(row.where), ...guards].join(' AND ');
                return {
                    covers: 1,
                    row: key,
                    column: only(row.values),
                    sql: expectRows(`UPDATE ${table} SET ${set} WHERE ${where}`, engine),
                };
            }),
        ...changes.inserts.map((insert) => ({
            covers: 1,
            row: draftRow(insert.id),
            column: only(insert.values),
            sql: [insertStatement(table, engine, Object.entries(insert.values), types)],
        })),
    ];
    let change = 1;
    return writes.flatMap(({ covers, sql, row, column }) => {
        const first = change;
        change += covers;
        return sql.map((text) => ({ sql: text, change: first, covers, row, column }));
    });
}

export function insertStatement(
    table: string,
    engine: SqlFamily,
    entries: [string, unknown][],
    types = new Map<string, string>(),
): string {
    if (!entries.length) return `INSERT INTO ${table} ${engine === 'mysql' ? '() VALUES ()' : 'DEFAULT VALUES'};`;
    const names = entries.map(([column]) => quoteName(column, engine)).join(', ');
    const values = entries.map(([column, entry]) => literal(entry, engine, types.get(column))).join(', ');
    return `INSERT INTO ${table} (${names}) VALUES (${values});`;
}

/** The statements as one transaction. Failing part way closes the connection, which rolls it back. */
export function transaction(statements: string[], engine: SqlFamily): string {
    // MySQL cannot prepare BEGIN.
    return [engine === 'mysql' ? 'SET autocommit = 0;' : 'BEGIN;', ...statements, 'COMMIT;'].join('\n');
}

export interface SaveFailure {
    message: string;
    /** The grid row to blame, as `Statement.row`. */
    row: string | null;
    column: string | null;
}

/**
 * The studio's script errors count the transaction's own statements and assume nothing undid them.
 * `name` says which row on screen a key stands for.
 */
export function saveError(
    message: string,
    statements: Statement[],
    name: (row: string) => string | null = () => null,
): SaveFailure {
    const failed = /^Statement (\d+) of \d+ failed: ([\s\S]*?)( The statements before it already ran\.)?$/.exec(
        message,
    );
    // Statement 1 opens the transaction.
    const broken = failed ? statements[Number(failed[1]) - 2] : undefined;
    if (!failed || !broken) {
        return {
            message: `${message.replace(' The statements before it already ran.', '')} Refresh the table to check what was saved.`,
            row: null,
            column: null,
        };
    }
    const reason = /row conflict|integer overflow|Subquery returns more than 1 row/i.test(failed[2])
        ? 'A row was changed or deleted since it was read. Discard, pick the table again and redo the edit.'
        : failed[2];
    const last = statements.at(-1);
    const total = last ? last.change + last.covers - 1 : 0;
    const column = /column "([^"]+)"/.exec(failed[2])?.[1] ?? broken.column ?? null;
    const row = broken.row ?? null;
    const named = row === null ? null : name(row);
    const which = named
        ? `${named}${column ? `, ${column}` : ''}`
        : broken.covers > 1
          ? `Deleting ${broken.covers} rows`
          : `Change ${broken.change} of ${total}`;
    return { message: `${which} failed: ${reason.replace(/\.$/, '')}. Nothing was saved.`, row, column };
}
