import type { DatabaseEngine } from './types';

type Kind = 'keyword' | 'function' | 'string' | 'number' | 'placeholder' | 'key' | 'punctuation' | 'comment' | 'plain';

interface Token {
    text: string;
    kind: Kind;
}

const COLORS: Record<Kind, string> = {
    keyword: 'font-semibold text-(--syntax-constant)',
    function: 'text-(--syntax-key)',
    key: 'text-(--syntax-key)',
    string: 'text-(--syntax-string)',
    number: 'text-(--syntax-number)',
    placeholder: 'text-(--syntax-type)',
    punctuation: 'text-muted-foreground',
    comment: 'text-muted-foreground italic',
    plain: '',
};

const SQL_KEYWORDS = new Set(
    [
        'ADD ALL ALTER ANALYZE AND ANY AS ASC BEGIN BETWEEN BY CASCADE CASE CHECK COLUMN COMMIT CONFLICT',
        'CONSTRAINT COPY CREATE CROSS DEFAULT DELETE DESC DISTINCT DO DROP ELSE END EXCEPT EXISTS EXPLAIN',
        'FALSE FETCH FILTER FOR FOREIGN FROM FULL GRANT GROUP HAVING ILIKE IN INDEX INNER INSERT INTERSECT',
        'INTERVAL INTO IS JOIN KEY LATERAL LEFT LIKE LIMIT LOCK NOT NOTHING NULL OFFSET ON OR ORDER OUTER',
        'OVER PARTITION PRAGMA PRIMARY REFERENCES RETURNING REVOKE RIGHT ROLLBACK SELECT SET SHOW TABLE THEN',
        'TO TRUE TRUNCATE UNION UNIQUE UPDATE USING VACUUM VALUES VIEW WHEN WHERE WINDOW WITH',
    ]
        .join(' ')
        .split(' '),
);

/** Each pattern has one capture group per kind, in the order listed beside it. */
const SQL = {
    pattern:
        /(--[^\n]*|\/\*[\s\S]*?(?:\*\/|$))|('(?:''|\\.|[^'\\])*'?)|("(?:""|[^"])*"?)|(\$\d+|\?)|(\b\d+(?:\.\d+)?\b)|([A-Za-z_]\w*)|([^\w\s'"$?])/g,
    kinds: ['comment', 'string', 'plain', 'placeholder', 'number', 'plain', 'punctuation'] as Kind[],
};

/** A MongoDB command document: keys, then strings, literals, numbers and punctuation. */
const JSON_DOCUMENT = {
    pattern:
        /("(?:\\.|[^"\\])*"(?=\s*:))|("(?:\\.|[^"\\])*"?)|\b(true|false|null)\b|(-?\b\d+(?:\.\d+)?\b)|([{}[\]:,])/g,
    kinds: ['key', 'string', 'keyword', 'number', 'punctuation'] as Kind[],
};

/** Redis keys are free text, so only the redaction mark and bare numbers are picked out. */
const REDIS_ARGUMENTS = {
    pattern: /(?<!\S)(?:(\?)|(-?\d+(?:\.\d+)?))(?!\S)/g,
    kinds: ['placeholder', 'number'] as Kind[],
};

function scan(text: string, grammar: { pattern: RegExp; kinds: Kind[] }): Token[] {
    const tokens: Token[] = [];
    let last = 0;
    for (const match of text.matchAll(grammar.pattern)) {
        if (match.index > last) tokens.push({ text: text.slice(last, match.index), kind: 'plain' });
        const group = match.slice(1).findIndex((part) => part !== undefined);
        last = match.index + match[0].length;
        tokens.push({ text: match[0], kind: grammar.kinds[group] });
    }
    if (last < text.length) tokens.push({ text: text.slice(last), kind: 'plain' });
    return tokens;
}

function sql(text: string): Token[] {
    let end = 0;
    return scan(text, SQL).map((token) => {
        end += token.text.length;
        if (token.kind !== 'plain' || !/^[A-Za-z_]/.test(token.text)) return token;
        if (SQL_KEYWORDS.has(token.text.toUpperCase())) return { ...token, kind: 'keyword' };
        return text.charAt(end) === '(' ? { ...token, kind: 'function' } : token;
    });
}

/** The first word names the operation; what follows depends on the engine. */
function commandLine(text: string, rest: typeof REDIS_ARGUMENTS): Token[] {
    const [, verb, tail] = /^(\S*)([\s\S]*)$/.exec(text) ?? ['', '', text];
    return [{ text: verb, kind: 'keyword' }, ...scan(tail, rest)];
}

function tokenize(text: string, engine: DatabaseEngine): Token[] {
    if (engine === 'redis') return commandLine(text, REDIS_ARGUMENTS);
    if (engine === 'mongodb') return commandLine(text, JSON_DOCUMENT);
    return sql(text);
}

export function HighlightedQuery({ text, engine }: { text: string; engine: DatabaseEngine }) {
    return tokenize(text, engine).map((token, index) =>
        token.kind === 'plain' ? (
            token.text
        ) : (
            <span key={index} className={COLORS[token.kind]}>
                {token.text}
            </span>
        ),
    );
}
