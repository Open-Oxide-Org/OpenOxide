import {
    type Completion,
    type CompletionContext,
    type CompletionResult,
    type CompletionSource,
    pickedCompletion,
    snippetCompletion,
} from '@codemirror/autocomplete';
import type { EditorView } from '@codemirror/view';
import type { SourcedCompletion } from './completionPopup';
import {
    DIALECT_KEYWORDS,
    MONGO_COLLECTION_KEYS,
    MONGO_COMMANDS,
    MONGO_KEYS,
    MONGO_OPERATORS,
    REDIS_COMMANDS,
    SQL_FUNCTIONS,
    SQL_KEYWORDS,
    SQL_TYPES,
    SYSTEM_TABLES,
} from './studioVocabulary';

export type StudioEngine = 'postgres' | 'mysql' | 'mariadb' | 'mongodb' | 'redis' | 'libsql';

export interface StudioItem {
    name: string;
    schema?: string | null;
    row_count?: number | null;
    type?: string | null;
}

export interface StudioCatalog {
    engine: StudioEngine;
    database: string | null;
    items: StudioItem[];
    /** Columns, or document fields, of the result on screen. */
    resultColumns: string[];
    /** Runs a read-only statement and returns its rows. */
    read: (query: string) => Promise<unknown[][]>;
}

interface TableRef {
    schema: string | null;
    name: string;
}

interface Column {
    name: string;
    type: string;
}

/** How long the popup waits for column names before showing without them. */
const COLUMN_WAIT_MS = 1500;
const RETRY_AFTER_MS = 10_000;

export type SqlFamily = 'mysql' | 'postgres' | 'libsql';

export const sqlFamily = (engine: StudioEngine): SqlFamily =>
    engine === 'mariadb' || engine === 'mysql' ? 'mysql' : engine === 'libsql' ? 'libsql' : 'postgres';

export function redisArgument(key: string): string {
    return /^[^\s"'\\]+$/.test(key) ? key : `"${key.replace(/\\/g, '\\\\').replace(/"/g, '\\"')}"`;
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

const RESERVED = new Set(SQL_KEYWORDS.flatMap((keyword) => keyword.split(' ')));

function sqlName(name: string, engine: SqlFamily): string {
    const plain = engine === 'postgres' ? /^[a-z_][a-z0-9_]*$/ : /^[A-Za-z_]\w*$/;
    if (plain.test(name) && !RESERVED.has(name.toUpperCase())) return name;
    const mark = engine === 'mysql' ? '`' : '"';
    return `${mark}${name.replaceAll(mark, mark + mark)}${mark}`;
}

export function sqlString(value: string, engine: SqlFamily): string {
    const escaped = engine === 'mysql' ? value.replaceAll('\\', '\\\\') : value;
    return `'${escaped.replaceAll("'", "''")}'`;
}

function columnQuery({ schema, name }: TableRef, engine: SqlFamily): string {
    const table = sqlString(name, engine);
    if (engine === 'libsql') return `SELECT name, type FROM pragma_table_info(${table})`;
    const fallback = engine === 'mysql' ? 'DATABASE()' : 'current_schema()';
    const type = engine === 'mysql' ? 'column_type' : 'data_type';
    return (
        `SELECT column_name, ${type} FROM information_schema.columns WHERE table_name = ${table} ` +
        `AND table_schema = ${schema ? sqlString(schema, engine) : fallback} ORDER BY ordinal_position`
    );
}

/** True inside a string literal or a comment, where nothing should be suggested. */
function inLiteral(text: string, engine: SqlFamily): boolean {
    // Double quotes are strings in MySQL and identifiers elsewhere.
    const strings =
        engine === 'mysql'
            ? /'(?:\\.|[^'\\])*'?|"(?:\\.|[^"\\])*"?|`[^`]*`?|(?:--\s|#).*|\/\*[\s\S]*?(?:\*\/|$)/g
            : /'(?:[^']|'')*'?|"[^"]*"?|`[^`]*`?|--.*|\/\*[\s\S]*?(?:\*\/|$)/g;
    for (const match of text.matchAll(strings)) {
        if (match.index + match[0].length < text.length) continue;
        const token = match[0];
        if (token.startsWith('--') || token.startsWith('#')) return true;
        if (token.startsWith('/*')) return !token.endsWith('*/');
        const quoted = token[0] === "'" || (token[0] === '"' && engine === 'mysql');
        return quoted && (token.length === 1 || !token.endsWith(token[0]));
    }
    return false;
}

const IDENTIFIER = '(?:`[^`]+`|"[^"]+"|[A-Za-z_][\\w$]*)';
const TABLE_REF = `${IDENTIFIER}(?:\\.${IDENTIFIER})?`;
const ALIASED = `${TABLE_REF}(?:\\s+(?:AS\\s+)?${IDENTIFIER})?`;

const unquote = (name: string) => name.replace(/^[`"]|[`"]$/g, '');

/** Tables the statement reads or writes, keyed by every name that can qualify a column. */
function referencedTables(sql: string, catalog: StudioCatalog): Map<string, TableRef> {
    const found = new Map<string, TableRef>();
    const clauses = new RegExp(
        `\\b(?:FROM|JOIN|UPDATE|INTO|DESCRIBE|TABLE)\\s+(${ALIASED}(?:\\s*,\\s*${ALIASED})*)`,
        'gi',
    );
    for (const clause of sql.matchAll(clauses)) {
        for (const part of clause[1].split(',')) {
            const match = new RegExp(`^\\s*(${TABLE_REF})(?:\\s+(?:AS\\s+)?(${IDENTIFIER}))?`, 'i').exec(part);
            if (!match) continue;
            const names = match[1].match(new RegExp(IDENTIFIER, 'g'))?.map(unquote) ?? [];
            const name = names[names.length - 1];
            const schema = names.length > 1 ? names[0] : null;
            const table = resolveTable(schema, name, catalog);
            if (!table) continue;
            found.set(name.toLowerCase(), table);
            const alias = match[2] ? unquote(match[2]) : null;
            if (alias && !RESERVED.has(alias.toUpperCase())) found.set(alias.toLowerCase(), table);
        }
    }
    return found;
}

function resolveTable(schema: string | null, name: string, catalog: StudioCatalog): TableRef | null {
    const item = catalog.items.find(
        (item) => same(item.name, name) && (!schema || (item.schema != null && same(item.schema, schema))),
    );
    if (item) return { schema: item.schema ?? null, name: item.name };
    const system = Object.entries(SYSTEM_TABLES[sqlFamily(catalog.engine)]).find(
        ([key]) => schema && same(key, schema),
    );
    const table = system?.[1].find((table) => same(table, name));
    return system && table ? { schema: system[0], name: table } : null;
}

/** Column names are asked for once per table and kept until the schema is reloaded. */
export function createColumnCache() {
    const tables = new Map<string, Promise<Column[]>>();
    return {
        clear: () => tables.clear(),
        load(table: TableRef, catalog: StudioCatalog): Promise<Column[]> {
            const key = JSON.stringify([catalog.database, table.schema, table.name]);
            let columns = tables.get(key);
            if (!columns) {
                columns = catalog.read(columnQuery(table, sqlFamily(catalog.engine))).then(
                    (rows) =>
                        rows.map(([name, type]) => ({
                            name: String(name),
                            type: typeof type === 'string' ? type : '',
                        })),
                    // Suggestions are a convenience: a refused lookup only leaves the columns out.
                    () => {
                        setTimeout(() => tables.delete(key), RETRY_AFTER_MS);
                        return [];
                    },
                );
                tables.set(key, columns);
            }
            const slow = new Promise<Column[]>((resolve) => setTimeout(() => resolve([]), COLUMN_WAIT_MS));
            return Promise.race([columns, slow]);
        },
    };
}

type ColumnCache = ReturnType<typeof createColumnCache>;

async function sqlCompletions(
    context: CompletionContext,
    catalog: StudioCatalog,
    cache: ColumnCache,
): Promise<CompletionResult | null> {
    const engine = sqlFamily(catalog.engine);
    const word = context.matchBefore(/[\w$]*/);
    const from = word?.from ?? context.pos;
    const typed = word?.text ?? '';
    const before = context.state.sliceDoc(0, from);
    if (inLiteral(before, engine)) return null;

    const qualifier = new RegExp(`(${IDENTIFIER}(?:\\.${IDENTIFIER})?)\\.[\`"]?$`).exec(before)?.[1];
    if (!typed && !qualifier && !context.explicit) return null;
    if (/^\d/.test(typed)) return null;

    // An opening quote is already there, so the name goes in bare.
    const quoted = /[`"]$/.test(before);
    const insert = (name: string) => (quoted ? name : sqlName(name, engine));
    const referenced = referencedTables(context.state.doc.toString(), catalog);
    const system = SYSTEM_TABLES[engine];
    const schemas = [
        ...new Set([...catalog.items.flatMap((item) => item.schema ?? []), ...Object.keys(system)]),
    ].filter(Boolean);
    const defaultSchema = engine === 'mysql' ? catalog.database : 'public';
    const isDefault = (schema?: string | null) => !schema || schema === defaultSchema;

    const columnOptions = async (tables: TableRef[], boost: number): Promise<Completion[]> => {
        const loaded = await Promise.all(tables.map((table) => cache.load(table, catalog)));
        const options = new Map<string, SourcedCompletion>();
        loaded.forEach((columns, index) => {
            const origin = tables.length > 1 ? tables[index].name : undefined;
            for (const { name, type } of columns) {
                const key = JSON.stringify([name, type]);
                const shared = options.get(key);
                if (shared) shared.origin = `${shared.origin}, ${origin}`;
                else
                    options.set(key, {
                        label: name,
                        apply: insert(name),
                        type: 'property',
                        detail: type || 'column',
                        origin,
                        boost,
                    });
            }
        });
        return [...options.values()];
    };
    const tableOption = (label: string, apply: string, item?: StudioItem, origin?: string): SourcedCompletion => ({
        label,
        apply,
        type: item?.type === 'view' ? 'view' : 'class',
        detail: item?.type === 'view' ? 'view' : 'table',
        origin,
        boost: 2,
    });

    if (qualifier) {
        const names = qualifier.match(new RegExp(IDENTIFIER, 'g'))?.map(unquote) ?? [];
        const [first, second] = names;
        if (!second) {
            const schema = schemas.find((schema) => same(schema, first));
            if (schema) {
                const listed = catalog.items.filter((item) => item.schema && same(item.schema, schema));
                const options = listed.map((item) => tableOption(item.name, insert(item.name), item));
                const builtin = Object.entries(system).find(([key]) => same(key, schema))?.[1] ?? [];
                options.push(...builtin.map((name) => tableOption(name, name)));
                return { from, options, validFor: /^[\w$]*$/ };
            }
        }
        const table = second
            ? resolveTable(first, second, catalog)
            : (referenced.get(first.toLowerCase()) ?? resolveTable(null, first, catalog));
        if (!table) return null;
        return { from, options: await columnOptions([table], 0), validFor: /^[\w$]*$/ };
    }

    const lower = typed !== '' && typed === typed.toLowerCase();
    const cased = (text: string) => (lower ? text.toLowerCase() : text);
    const wantsTable = /\b(?:FROM|JOIN|UPDATE|INTO|TABLE|DESCRIBE)\s+[`"]?$/i.test(before);

    const options: Completion[] = catalog.items.map((item) => {
        const qualified = !isDefault(item.schema);
        return tableOption(
            item.name,
            qualified && !quoted ? `${insert(item.schema ?? '')}.${insert(item.name)}` : insert(item.name),
            item,
            qualified ? (item.schema ?? undefined) : undefined,
        );
    });
    options.push(...schemas.map((label) => ({ label, type: 'namespace', detail: 'schema', boost: 1 })));

    if (!wantsTable) {
        const columns = await columnOptions([...new Set(referenced.values())].slice(0, 8), 8);
        const known = new Set(columns.map((column) => column.label));
        options.push(...columns);
        options.push(
            ...catalog.resultColumns
                .filter((name) => !known.has(name) && /^[A-Za-z_]\w*$/.test(name))
                .map((name) => ({ label: name, apply: insert(name), type: 'property', detail: 'result column' })),
        );
        options.push(
            ...[...SQL_KEYWORDS, ...(DIALECT_KEYWORDS[engine] ?? [])].map((keyword) => ({
                label: cased(keyword),
                type: 'keyword',
                detail: 'keyword',
            })),
            ...SQL_TYPES[engine].map((name) => ({
                label: cased(name),
                type: 'type',
                detail: 'data type',
                boost: -2,
            })),
            ...SQL_FUNCTIONS[engine].map((name) =>
                snippetCompletion(`${cased(name)}(\${})`, {
                    label: cased(name),
                    type: 'function',
                    detail: 'fn',
                    boost: -1,
                }),
            ),
        );
    }
    // Asked again on each keystroke: keyword case and table context follow what is typed.
    return { from, options };
}

/** Inserts a JSON string, reusing the quotes already around the cursor. */
function insertString(name: string, suffix: string) {
    return (view: EditorView, completion: Completion, from: number, to: number) => {
        const start = view.state.sliceDoc(from - 1, from) === '"' ? from - 1 : from;
        const end = view.state.sliceDoc(to, to + 1) === '"' ? to + 1 : to;
        const hasColon = /^\s*:/.test(view.state.sliceDoc(end, end + 20));
        const insert = `${JSON.stringify(name)}${hasColon ? '' : suffix}`;
        view.dispatch({
            changes: { from: start, to: end, insert },
            selection: { anchor: start + insert.length },
            annotations: pickedCompletion.of(completion),
            userEvent: 'input.complete',
        });
    };
}

function mongoCompletions(context: CompletionContext, catalog: StudioCatalog): CompletionResult | null {
    const word = context.matchBefore(/[$\w.-]*/);
    const from = word?.from ?? context.pos;
    const typed = word?.text ?? '';
    const before = context.state.sliceDoc(0, from);
    const quoted = before.endsWith('"');
    if (!typed && !quoted && !context.explicit) return null;
    const lead = (quoted ? before.slice(0, -1) : before).trimEnd();
    const option = (name: string, detail: string, type: string, suffix: string, boost = 0): Completion => ({
        label: name,
        detail,
        type,
        boost,
        apply: insertString(name, suffix),
    });

    if (lead.endsWith(':')) {
        const key = /"([$\w]+)"\s*:$/.exec(lead)?.[1] ?? '';
        let options: Completion[] = [];
        if (MONGO_COLLECTION_KEYS.has(key)) {
            options = catalog.items.map((item) => option(item.name, 'collection', 'class', ''));
        } else if (key === 'key') {
            options = catalog.resultColumns.map((name) => option(name, 'field', 'property', ''));
        }
        return options.length ? { from, options } : null;
    }

    const root = /^\s*\{$/.test(lead);
    const options = [
        ...MONGO_COMMANDS.map((name) => option(name, 'command', 'function', ': ', root ? 20 : -5)),
        ...MONGO_KEYS.map((name) => option(name, 'option', 'keyword', ': ', root ? -5 : 2)),
        ...MONGO_OPERATORS.map(([name, kind]) => option(name, `${kind} operator`, 'operator', ': ')),
        ...catalog.resultColumns.map((name) => option(name, 'field', 'property', ': ', 4)),
    ];
    return { from, options, validFor: /^[$\w.-]*$/ };
}

function redisCompletions(context: CompletionContext, catalog: StudioCatalog): CompletionResult | null {
    const line = context.state.doc.lineAt(context.pos);
    const before = context.state.sliceDoc(line.from, context.pos);
    const start = before.length - before.trimStart().length;
    const typed = before.slice(start);
    if (!typed && !context.explicit) return null;

    const upper = typed.toUpperCase();
    const commandName = !/\s/.test(typed);
    const subcommand = REDIS_COMMANDS.filter((command) => command.name.includes(' ') && command.name.startsWith(upper));
    if (commandName || subcommand.length > 0) {
        const lower = typed !== '' && typed === typed.toLowerCase();
        const options = (commandName ? REDIS_COMMANDS : subcommand).map((command) => {
            const name = lower ? command.name.toLowerCase() : command.name;
            return {
                label: name,
                apply: command.signature ? `${name} ` : name,
                type: 'function',
                detail: command.signature,
                info: command.info,
            };
        });
        return { from: line.from + start, options };
    }

    const partial = /(?:"(?:\\.|[^"\\])*"?|\S*)$/.exec(typed)?.[0] ?? '';
    const words = typed.slice(0, typed.length - partial.length).match(/"(?:\\.|[^"\\])*"|\S+/g) ?? [];
    const command = REDIS_COMMANDS.find(({ name }) =>
        name.split(' ').every((part, index) => words[index]?.toUpperCase() === part),
    );
    if (!command) return null;
    const argument = words.length - command.name.split(' ').length;
    const takesKey =
        command.keys === 'all' ||
        (command.keys === 'pairs' && argument % 2 === 0) ||
        ((command.keys === 'first' || command.keys === 'second') && argument === 0);
    if (!takesKey || catalog.items.length === 0) return null;
    return {
        from: context.pos - partial.length,
        options: catalog.items.map((item) => ({
            label: redisArgument(item.name),
            type: 'variable',
            detail: item.type ? `key · ${item.type}` : 'key',
        })),
    };
}

/** `catalog` is read on every request, so the editor keeps one source while the data changes. */
export function studioCompletionSource(catalog: () => StudioCatalog, cache: ColumnCache): CompletionSource {
    return (context) => {
        const current = catalog();
        if (current.engine === 'mongodb') return mongoCompletions(context, current);
        if (current.engine === 'redis') return redisCompletions(context, current);
        return sqlCompletions(context, current, cache);
    };
}
