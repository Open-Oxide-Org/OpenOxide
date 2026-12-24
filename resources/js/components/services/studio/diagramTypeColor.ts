/** Syntax colours for column types, shared by the canvas and the image export. */

export type TypeFamily = 'string' | 'number' | 'boolean' | 'temporal' | 'structured' | 'other';

const FAMILIES: Record<Exclude<TypeFamily, 'other'>, string[]> = {
    string: [
        'char',
        'character',
        'bpchar',
        'nchar',
        'varchar',
        'nvarchar',
        'string',
        'name',
        'text',
        'tinytext',
        'mediumtext',
        'longtext',
        'citext',
        'clob',
        'uuid',
        'enum',
        'set',
    ],
    number: [
        'int',
        'integer',
        'int2',
        'int4',
        'int8',
        'tinyint',
        'smallint',
        'mediumint',
        'bigint',
        'serial',
        'smallserial',
        'bigserial',
        'numeric',
        'decimal',
        'money',
        'float',
        'float4',
        'float8',
        'double',
        'real',
    ],
    boolean: ['bool', 'boolean'],
    temporal: ['date', 'time', 'timetz', 'timestamp', 'timestamptz', 'datetime', 'interval', 'year'],
    structured: ['json', 'jsonb', 'xml', 'array'],
};

export function typeFamily(type: string): TypeFamily {
    const value = type.trim().toLowerCase();
    // An array of anything reads as a structure first.
    if (value.endsWith('[]')) return 'structured';
    const base = value.split(/[\s(]/)[0];
    const family = (Object.keys(FAMILIES) as (keyof typeof FAMILIES)[]).find((key) => FAMILIES[key].includes(base));
    // Postgres enums go by their own names, which by convention say so.
    return family ?? (base.endsWith('enum') ? 'string' : 'other');
}

/** `token` is the CSS variable the export reads; `className` paints the same one on the canvas. */
export const TYPE_COLORS = {
    string: { token: 'erd-type-string', className: 'text-(--erd-type-string)' },
    number: { token: 'erd-type-number', className: 'text-(--erd-type-number)' },
    boolean: { token: 'erd-type-boolean', className: 'text-(--erd-type-boolean)' },
    temporal: { token: 'erd-type-temporal', className: 'text-(--erd-type-temporal)' },
    structured: { token: 'erd-type-structured', className: 'text-(--erd-type-structured)' },
    other: { token: 'muted-foreground', className: 'text-muted-foreground group-data-lit/row:text-foreground/70' },
} as const satisfies Record<TypeFamily, { token: string; className: string }>;

const PUNCTUATION = { token: 'erd-type-punctuation', className: 'text-(--erd-type-punctuation)' } as const;
const PARAMETER = { token: 'erd-type-parameter', className: 'text-(--erd-type-parameter)' } as const;

export const TYPE_TOKENS = [...Object.values(TYPE_COLORS), PUNCTUATION, PARAMETER].map((color) => color.token);

/**
 * Splits a type, as shown, into its name, its brackets and commas, and the sizes between parentheses, each
 * with its colour. `family` comes from the whole type, which `shown` may be a clipped form of.
 */
export function typeParts(shown: string, family: TypeFamily) {
    let depth = 0;
    return shown
        .split(/(\[\]|[(),])/)
        .filter(Boolean)
        .map((text) => {
            if (text === '(') depth++;
            if (text === ')') depth--;
            if (/^(\[\]|[(),])$/.test(text)) return { text, ...PUNCTUATION };
            if (depth > 0 && /^\s*\d+\s*$/.test(text)) return { text, ...PARAMETER };
            return { text, ...TYPE_COLORS[family] };
        });
}
