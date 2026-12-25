import { describe, expect, it } from 'vite-plus/test';
import { type TypeFamily, typeFamily, typeParts } from './diagramTypeColor';

describe('column type families', () => {
    it.each<[TypeFamily, string[]]>([
        ['string', ['character varying(21)', 'varchar', 'TEXT', 'uuid', 'citext', "enum('a','b')", 'role_enum']],
        ['number', ['integer', 'bigint', 'numeric(10,2)', 'double precision', 'int unsigned', 'bigserial']],
        ['boolean', ['boolean', 'bool']],
        ['temporal', ['date', 'timestamp(3) with time zone', 'datetime', 'interval']],
        ['structured', ['json', 'jsonb', 'xml', 'integer[]', 'character varying[]']],
        ['other', ['bytea', 'blob', 'varbinary(16)', 'tsvector', '']],
    ])('reads %s types', (family, types) => {
        expect(types.map(typeFamily)).toEqual(types.map(() => family));
    });
});

describe('column type parts', () => {
    const read = (type: string) =>
        typeParts(type, typeFamily(type)).map(({ text, token }) => [text, token.replace('erd-type-', '')]);

    it('sets brackets and sizes apart from the name', () => {
        expect(read('numeric(10,2)')).toEqual([
            ['numeric', 'number'],
            ['(', 'punctuation'],
            ['10', 'parameter'],
            [',', 'punctuation'],
            ['2', 'parameter'],
            [')', 'punctuation'],
        ]);
    });

    it('keeps digits in a name with the name, and reads array brackets as punctuation', () => {
        expect(read('int4[]')).toEqual([
            ['int4', 'structured'],
            ['[]', 'punctuation'],
        ]);
    });
});
