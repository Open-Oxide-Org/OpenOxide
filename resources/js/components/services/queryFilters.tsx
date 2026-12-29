import {
    CircleDashed,
    CircleDot,
    CirclePlay,
    CirclePlus,
    Clock,
    Database,
    Layers,
    Lock,
    Pencil,
    Search,
    Table2,
    Terminal,
    Trash2,
    User,
} from 'lucide-react';
import type { ReactNode } from 'react';
import type { SearchSelectOption } from '../ui/search-select';
import type { QueryEntry, View } from './DatabaseQueries';
import type { DatabaseEngine } from './types';

export type Facet = 'operation' | 'state' | 'user' | 'database';

/** `all`, or one of the values a facet derives from the rows. */
export type Choices = Record<Facet, string>;

export const NO_CHOICES: Choices = { operation: 'all', state: 'all', user: 'all', database: 'all' };

const LOCK_WAIT = 'Waiting on lock';

const icon = (Icon: typeof Layers, className?: string) => <Icon className={`size-3.5 ${className ?? ''}`} />;

const SQL_OPERATIONS: Record<string, string> = {
    SELECT: 'SELECT',
    INSERT: 'INSERT',
    UPDATE: 'UPDATE',
    DELETE: 'DELETE',
    CREATE: 'DDL',
    ALTER: 'DDL',
    DROP: 'DDL',
    TRUNCATE: 'DDL',
};

/** A SQL statement's kind, or the command's own name for Redis and MongoDB. */
function operation(query: string, engine: DatabaseEngine): string {
    const verb = /[A-Za-z]+/.exec(query.replace(/^\s*(?:--[^\n]*\n|\/\*[\s\S]*?\*\/)\s*/, ''))?.[0] ?? '';
    if (engine === 'redis' || engine === 'mongodb') return verb || 'Other';
    const word = verb.toUpperCase();
    // A common table expression is named for what it ends up doing.
    if (word === 'WITH') return /\b(INSERT|UPDATE|DELETE)\b/i.exec(query)?.[1].toUpperCase() ?? 'SELECT';
    return SQL_OPERATIONS[word] ?? 'Other';
}

/** Wait events vary per row, so rows group by what the session is doing. */
function stateGroup(state: string, engine: DatabaseEngine): string {
    if (/· Lock:|waiting for lock/.test(state)) return LOCK_WAIT;
    return state.split(engine === 'mongodb' ? ' ' : ' · ')[0];
}

const OPERATION_ORDER = ['SELECT', 'INSERT', 'UPDATE', 'DELETE', 'DDL'];

const OPERATION_ICONS: Record<string, ReactNode> = {
    SELECT: icon(Search, 'text-sky-500'),
    INSERT: icon(CirclePlus, 'text-emerald-500'),
    UPDATE: icon(Pencil, 'text-amber-500'),
    DELETE: icon(Trash2, 'text-rose-500'),
    DDL: icon(Table2, 'text-violet-500'),
    Other: icon(CircleDashed, 'text-muted-foreground'),
};

function stateIcon(state: string) {
    if (state === LOCK_WAIT) return icon(Lock, 'text-rose-500');
    if (state === 'active') return icon(CirclePlay, 'text-emerald-500');
    if (state.startsWith('idle')) return icon(Clock, 'text-amber-500');
    return icon(CircleDot, 'text-muted-foreground');
}

const FACETS: {
    key: Facet;
    title: string;
    all: string;
    value: (entry: QueryEntry, engine: DatabaseEngine) => string;
    icon: (value: string) => ReactNode;
    /** Views that offer the filter even with no rows to choose from. */
    always: View[];
    /** Views that offer it only once the rows have enough distinct values to tell apart. */
    views: View[];
}[] = [
    {
        key: 'operation',
        title: 'Query type',
        all: 'All types',
        value: (entry, engine) => operation(entry.query, engine),
        icon: (value) => OPERATION_ICONS[value] ?? icon(Terminal, 'text-muted-foreground'),
        always: ['top'],
        views: [],
    },
    {
        key: 'state',
        title: 'State',
        all: 'All states',
        value: (entry, engine) => stateGroup(entry.state, engine),
        icon: stateIcon,
        always: ['active'],
        views: ['top'],
    },
    {
        key: 'user',
        title: 'User',
        all: 'All users',
        value: (entry) => entry.user,
        icon: () => icon(User, 'text-muted-foreground'),
        always: ['active'],
        views: ['top'],
    },
    {
        key: 'database',
        title: 'Database',
        all: 'All databases',
        value: (entry) => entry.database,
        icon: () => icon(Database, 'text-muted-foreground'),
        always: ['active'],
        views: ['top'],
    },
];

const rank = (value: string) => {
    const index = OPERATION_ORDER.indexOf(value);
    if (value === 'Other') return OPERATION_ORDER.length + 1;
    return index === -1 ? OPERATION_ORDER.length : index;
};

/** The mark a filter option carries, for the same value in a table cell. */
export function facetMark(key: Facet, value: string, engine: DatabaseEngine): ReactNode {
    const facet = FACETS.find((candidate) => candidate.key === key);
    if (!facet) return null;
    const of = { query: value, state: value, user: value, database: value } as QueryEntry;
    const group = facet.value(of, engine);
    return group ? facet.icon(group) : null;
}

/** The rows left by the search and filters, and each filter's options counted against the others. */
export function filterQueries(
    entries: QueryEntry[],
    { view, engine, search, choices }: { view: View; engine: DatabaseEngine; search: string; choices: Choices },
) {
    const needle = search.trim().toLowerCase();
    const found = entries.filter((entry) =>
        [entry.query, entry.user, entry.database, entry.state].join(' ').toLowerCase().includes(needle),
    );
    const facets = FACETS.filter((facet) => facet.always.includes(view) || facet.views.includes(view));
    const passes = (entry: QueryEntry, except?: Facet) =>
        facets.every(
            (facet) =>
                facet.key === except ||
                choices[facet.key] === 'all' ||
                facet.value(entry, engine) === choices[facet.key],
        );

    const menus = facets.flatMap((facet) => {
        const chosen = choices[facet.key];
        const present = new Set(entries.map((entry) => facet.value(entry, engine)).filter(Boolean));
        // Rows change between polls, so the chosen value stays listed even at zero.
        // A column worth telling apart: one state, or at least two users or databases.
        const least = facet.key === 'state' ? 1 : 2;
        if (!facet.always.includes(view) && chosen === 'all' && present.size < least) return [];
        if (chosen !== 'all') present.add(chosen);
        const others = found.filter((entry) => passes(entry, facet.key));
        const option = (value: string, label: string, mark: ReactNode, count: number): SearchSelectOption => ({
            value,
            label,
            icon: mark,
            detail: String(count),
            inlineDetail: true,
        });
        const options = [
            option('all', facet.all, icon(Layers), others.length),
            ...[...present]
                .sort((a, b) => rank(a) - rank(b) || a.localeCompare(b))
                .map((value) =>
                    option(
                        value,
                        value,
                        facet.icon(value),
                        others.filter((entry) => facet.value(entry, engine) === value).length,
                    ),
                ),
        ];
        return [{ key: facet.key, title: facet.title, value: chosen, options }];
    });

    return { rows: found.filter((entry) => passes(entry)), menus };
}
