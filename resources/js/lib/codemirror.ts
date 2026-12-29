import {
    acceptCompletion,
    autocompletion,
    closeCompletion,
    type Completion,
    type CompletionContext,
    type CompletionResult,
    completeFromList,
    type CompletionSource,
    snippetCompletion,
} from '@codemirror/autocomplete';
import { yaml } from '@codemirror/lang-yaml';
import {
    HighlightStyle,
    indentUnit,
    type StreamParser,
    StreamLanguage,
    syntaxHighlighting,
} from '@codemirror/language';
import { dockerFile } from '@codemirror/legacy-modes/mode/dockerfile';
import { javascript, json } from '@codemirror/legacy-modes/mode/javascript';
import { nginx } from '@codemirror/legacy-modes/mode/nginx';
import { properties } from '@codemirror/legacy-modes/mode/properties';
import { python } from '@codemirror/legacy-modes/mode/python';
import { shell } from '@codemirror/legacy-modes/mode/shell';
import { mariaDB, mySQL, pgSQL, sqlite } from '@codemirror/legacy-modes/mode/sql';
import { toml } from '@codemirror/legacy-modes/mode/toml';
import { type Diagnostic, linter, lintGutter } from '@codemirror/lint';
import { type Extension, Prec, RangeSetBuilder } from '@codemirror/state';
import {
    Decoration,
    type DecorationSet,
    EditorView,
    keymap,
    MatchDecorator,
    tooltips,
    ViewPlugin,
    type ViewUpdate,
} from '@codemirror/view';
import { tags } from '@lezer/highlight';
import { load, YAMLException } from 'js-yaml';
import { completionPopupOptions, completionPopupTheme } from './completionPopup';
import type { StudioEngine } from './studioCompletion';

export type CodeLanguage =
    | 'yaml'
    | 'toml'
    | 'sql'
    | 'shell'
    | 'json'
    | 'headers'
    | 'redis'
    | 'javascript'
    | 'python'
    | 'nginx'
    | 'properties'
    | 'dockerfile'
    | 'plain';

// Colours follow the app's card surface; the app marks dark mode with `.dark` on the root element.
const theme = EditorView.theme({
    '&': {
        '--vsc-bg': 'var(--card)',
        '--vsc-fg': '#27272a',
        '--vsc-line-number': 'rgba(0, 0, 0, 0.28)',
        '--vsc-line-number-active': 'rgba(0, 0, 0, 0.7)',
        '--vsc-line-border': 'transparent',
        '--vsc-active-line': 'rgba(0, 0, 0, 0.035)',
        '--vsc-selection': 'rgba(59, 130, 246, 0.25)',
        '--vsc-selection-inactive': 'rgba(0, 0, 0, 0.07)',
        '--vsc-guide': 'rgba(0, 0, 0, 0.08)',
        '--vsc-widget': 'var(--card)',
        '--vsc-widget-border': 'var(--border)',
        '--vsc-key': 'var(--syntax-key)',
        '--vsc-string': 'var(--syntax-string)',
        '--vsc-number': 'var(--syntax-number)',
        '--vsc-constant': 'var(--syntax-constant)',
        '--vsc-comment': '#9a9aa3',
        '--vsc-type': 'var(--syntax-type)',
        height: '100%',
        fontSize: '12.5px',
        color: 'var(--vsc-fg)',
        backgroundColor: 'var(--vsc-bg)',
    },
    '.dark &': {
        '--vsc-fg': '#d4d4d8',
        '--vsc-line-number': 'rgba(255, 255, 255, 0.22)',
        '--vsc-line-number-active': 'rgba(255, 255, 255, 0.65)',
        '--vsc-active-line': 'rgba(255, 255, 255, 0.04)',
        '--vsc-selection': 'rgba(96, 165, 250, 0.28)',
        '--vsc-selection-inactive': 'rgba(255, 255, 255, 0.08)',
        '--vsc-guide': 'rgba(255, 255, 255, 0.07)',
        '--vsc-comment': '#71717a',
    },
    '&.cm-focused': { outline: 'none' },
    '.cm-scroller': {
        fontFamily:
            "'Cascadia Code', 'Cascadia Mono', Consolas, 'JetBrains Mono', Menlo, 'DejaVu Sans Mono', monospace",
        lineHeight: '20px',
    },
    '.cm-content': { caretColor: 'var(--vsc-fg)' },
    '.cm-cursor': { borderLeft: '1.5px solid var(--vsc-fg)' },
    '.cm-gutters': {
        backgroundColor: 'var(--vsc-bg)',
        color: 'var(--vsc-line-number)',
        border: 'none',
    },
    '.cm-lineNumbers .cm-gutterElement': {
        minWidth: '40px',
        padding: '0 10px 0 12px',
    },
    '.cm-activeLine': { backgroundColor: 'var(--vsc-active-line)' },
    '.cm-activeLineGutter': {
        backgroundColor: 'var(--vsc-active-line)',
        color: 'var(--vsc-line-number-active)',
    },
    '.cm-selectionBackground': {
        backgroundColor: 'var(--vsc-selection-inactive)',
    },
    '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground': {
        backgroundColor: 'var(--vsc-selection)',
    },
    '.cm-selectionMatch': {
        backgroundColor: 'color-mix(in srgb, var(--vsc-selection) 55%, transparent)',
    },
    '&.cm-focused .cm-matchingBracket, .cm-matchingBracket': {
        backgroundColor: 'var(--vsc-selection)',
        outline: 'none',
    },
    '.cm-indent-guides': {
        backgroundImage: 'repeating-linear-gradient(to right, var(--vsc-guide) 0 1px, transparent 1px 2ch)',
        backgroundSize: 'calc(var(--indent) * 1ch) 100%',
        // Matches the left padding of `.cm-line`.
        backgroundPosition: '6px 0',
        backgroundRepeat: 'no-repeat',
    },
    '.cm-tooltip': { pointerEvents: 'auto', zIndex: '200' },
    '.cm-panels, .cm-tooltip': {
        backgroundColor: 'var(--vsc-widget)',
        color: 'var(--vsc-fg)',
        borderColor: 'var(--vsc-widget-border)',
    },
    '.cm-textfield, .cm-button': {
        backgroundColor: 'var(--vsc-bg)',
        backgroundImage: 'none',
        color: 'var(--vsc-fg)',
        border: '1px solid var(--vsc-widget-border)',
    },
});

const highlight = HighlightStyle.define([
    {
        tag: [tags.propertyName, tags.definition(tags.propertyName)],
        color: 'var(--vsc-key)',
    },
    // YAML's unquoted scalars are tagged as content; VS Code colours them as strings.
    {
        tag: [tags.content, tags.string, tags.special(tags.string)],
        color: 'var(--vsc-string)',
    },
    { tag: tags.number, color: 'var(--vsc-number)' },
    {
        tag: [tags.bool, tags.null, tags.atom, tags.keyword],
        color: 'var(--vsc-constant)',
    },
    { tag: [tags.labelName, tags.typeName], color: 'var(--vsc-type)' },
    { tag: tags.comment, color: 'var(--vsc-comment)' },
]);

// Highest precedence nests the mark inside the syntax highlighting span, so its colour wins.
function decorations(matcher: MatchDecorator) {
    const plugin = ViewPlugin.fromClass(
        class {
            decorations;
            constructor(view: EditorView) {
                this.decorations = matcher.createDeco(view);
            }
            update(update: ViewUpdate) {
                this.decorations = matcher.updateDeco(update, this.decorations);
            }
        },
        { decorations: (value) => value.decorations },
    );
    return Prec.highest(plugin);
}

// The YAML grammar does not tell numbers and booleans apart from other plain scalars.
const yamlScalar = (pattern: string, color: string) =>
    decorations(
        new MatchDecorator({
            regexp: new RegExp(`(?<=^\\s*(?:-\\s+)?(?:[^#'"]*?:\\s+)?)(?:${pattern})(?=\\s*(?:#|$))`, 'g'),
            decoration: Decoration.mark({
                attributes: { style: `color: var(${color})` },
            }),
        }),
    );

const yamlScalars = [
    yamlScalar('-?\\d+(?:\\.\\d+)?', '--vsc-number'),
    yamlScalar('true|false|null|~', '--vsc-constant'),
];

// Shell commands: builtins read as keys, `$VARS` as types, pipes and redirects stand out.
const shellHighlight = HighlightStyle.define([
    { tag: tags.standard(tags.variableName), color: 'var(--vsc-key)' },
    { tag: [tags.variableName, tags.definition(tags.variableName)], color: 'var(--vsc-type)' },
    { tag: [tags.operator, tags.punctuation], color: 'var(--vsc-number)' },
]);

// INI and unit files: `[Section]` headers, `Key=` names and their values.
const propertiesHighlight = HighlightStyle.define([
    { tag: tags.heading, color: 'var(--vsc-type)', fontWeight: '600' },
    { tag: tags.definition(tags.variableName), color: 'var(--vsc-key)' },
    { tag: tags.quote, color: 'var(--vsc-string)' },
]);

// Quoted identifiers stand apart from string literals.
const sqlHighlight = HighlightStyle.define([{ tag: tags.special(tags.string), color: 'var(--vsc-key)' }]);

// The stock Postgres mode reads `"name"` as a bare word, which colours reserved names as keywords.
const baseTokenizer = pgSQL.startState?.(2);
const postgres: typeof pgSQL = {
    ...pgSQL,
    token: (stream, state) =>
        (state as { tokenize: unknown }).tokenize === (baseTokenizer as { tokenize: unknown }).tokenize &&
        stream.match(/^"(?:[^"]|"")*"/)
            ? 'string.special'
            : pgSQL.token(stream, state),
};

function sqlDialect(engine: StudioEngine) {
    switch (engine) {
        case 'mysql':
            return mySQL;
        case 'mariadb':
            return mariaDB;
        case 'postgres':
            return postgres;
        default:
            return sqlite;
    }
}

// HTTP headers, one `Name: value` per line.
const headersParser: StreamParser<unknown> = {
    token(stream) {
        if (stream.sol()) {
            if (stream.match(/^[^:\s]+(?=\s*:)/)) return 'propertyName';
        }
        if (stream.eat(':')) return 'operator';
        stream.skipToEnd();
        return 'string';
    },
};

// Redis, one command per line. These verbs are followed by a subcommand rather than a key.
const REDIS_CONTAINERS = new Set(
    'ACL CLIENT CLUSTER COMMAND CONFIG FUNCTION LATENCY MEMORY MODULE OBJECT PUBSUB SCRIPT SLOWLOG XGROUP XINFO'.split(
        ' ',
    ),
);
const REDIS_OPTIONS = new Set(
    [
        'EX PX EXAT PXAT NX XX KEEPTTL GET SET MATCH COUNT TYPE WITHSCORES WITHVALUES LIMIT BYSCORE BYLEX REV',
        'ASC DESC ALPHA BY STORE BEFORE AFTER LEFT RIGHT CH INCR LT GT MIN MAX SUM WEIGHTS AGGREGATE',
        'STREAMS BLOCK MAXLEN MINID SAMPLES REPLACE ASYNC SYNC',
    ]
        .join(' ')
        .split(' '),
);

interface RedisState {
    command: string;
    words: number;
}

const redisParser: StreamParser<RedisState> = {
    startState: () => ({ command: '', words: 0 }),
    token(stream, state) {
        if (stream.sol()) state.words = 0;
        if (stream.eatSpace()) return null;
        if (stream.match(/^(?:#|\/\/).*/)) return 'comment';
        const position = state.words++;
        if (stream.match(/^"(?:\\.|[^"\\])*"?/) || stream.match(/^'(?:\\.|[^'\\])*'?/)) return 'string';
        stream.match(/^\S+/);
        const word = stream.current();
        const upper = word.toUpperCase();
        if (position === 0) {
            state.command = upper;
            return 'keyword';
        }
        if (/^\(?(?:[+-]?\d+(?:\.\d+)?|[+-]inf)$/i.test(word)) return 'number';
        // The first argument is normally a key, even one named like an option.
        if (position === 1 ? REDIS_CONTAINERS.has(state.command) : REDIS_OPTIONS.has(upper)) return 'typeName';
        return /[:*?[]/.test(word) ? 'propertyName' : null;
    },
    languageData: { commentTokens: { line: '#' } },
};

const placeholderMatcher = new MatchDecorator({
    regexp: /\{\{[^}]*\}\}/g,
    decoration: Decoration.mark({
        class: 'bg-amber-500/15 text-amber-700 dark:bg-[#ffa657]/20 dark:text-[#ffa657]',
    }),
});

const templatePlaceholders = decorations(placeholderMatcher);

function indentOf(view: EditorView, number: number): number {
    // A blank line continues the guides of the block around it, so look ahead for the next text.
    for (let next = number; next <= view.state.doc.lines; next++) {
        const { text } = view.state.doc.line(next);
        if (text.trim()) return text.length - text.trimStart().length;
    }
    return 0;
}

function buildIndentGuides(view: EditorView): DecorationSet {
    const guides = new RangeSetBuilder<Decoration>();
    for (const { from, to } of view.visibleRanges) {
        for (let position = from; position <= to;) {
            const line = view.state.doc.lineAt(position);
            const indent = indentOf(view, line.number);
            if (indent > 0) {
                guides.add(
                    line.from,
                    line.from,
                    Decoration.line({
                        class: 'cm-indent-guides',
                        attributes: { style: `--indent: ${indent}` },
                    }),
                );
            }
            position = line.to + 1;
        }
    }
    return guides.finish();
}

const indentGuides = ViewPlugin.fromClass(
    class {
        decorations;
        constructor(view: EditorView) {
            this.decorations = buildIndentGuides(view);
        }
        update(update: ViewUpdate) {
            if (update.docChanged || update.viewportChanged) this.decorations = buildIndentGuides(update.view);
        }
    },
    { decorations: (plugin) => plugin.decorations },
);

function yamlDiagnostics(view: EditorView): Diagnostic[] {
    try {
        load(view.state.doc.toString());
        return [];
    } catch (error) {
        if (!(error instanceof YAMLException)) throw error;
        const from = Math.min(error.mark?.position ?? 0, view.state.doc.length);
        return [
            {
                from,
                to: view.state.doc.lineAt(from).to,
                severity: 'error',
                message: error.reason,
            },
        ];
    }
}

function languageSupport(language: CodeLanguage, engine: StudioEngine): Extension {
    switch (language) {
        case 'toml':
            return StreamLanguage.define(toml);
        case 'sql':
            return StreamLanguage.define(sqlDialect(engine));
        case 'shell':
            return StreamLanguage.define(shell);
        case 'json':
            return StreamLanguage.define(json);
        case 'headers':
            return StreamLanguage.define(headersParser);
        case 'redis':
            return StreamLanguage.define(redisParser);
        case 'yaml':
            return yaml();
        case 'javascript':
            return StreamLanguage.define(javascript);
        case 'python':
            return StreamLanguage.define(python);
        case 'nginx':
            return StreamLanguage.define(nginx);
        case 'properties':
            return StreamLanguage.define(properties);
        case 'dockerfile':
            return StreamLanguage.define(dockerFile);
        case 'plain':
            return [];
    }
}

const command = (label: string, detail: string, apply?: string): Completion =>
    apply ? snippetCompletion(apply, { label, detail, type: 'function' }) : { label, detail, type: 'function' };
const keyword = (label: string, apply: string, detail: string): Completion =>
    snippetCompletion(apply, { label, detail, type: 'keyword' });

const SHELL_COMPLETIONS: Completion[] = [
    command('echo', 'print text', 'echo "${}"'),
    command('curl -fsS', 'fail on HTTP errors, quiet but show errors', 'curl -fsS ${https://example.com}'),
    command('curl -X POST', 'POST request', "curl -fsS -X POST -H 'Content-Type: application/json' -d '${}' ${url}"),
    command('docker ps', 'list running containers'),
    command('docker ps -a', 'list all containers'),
    command('docker logs', 'container logs', 'docker logs --tail ${100} ${container}'),
    command('docker exec', 'run in a container', 'docker exec ${container} ${command}'),
    command('docker service ls', 'list swarm services'),
    command('docker service update', 'update a swarm service', 'docker service update --force ${service}'),
    command('docker compose up -d', 'start compose stack'),
    command('docker compose down', 'stop compose stack'),
    command('docker compose pull', 'pull compose images'),
    command('docker system prune -f', 'remove unused data'),
    command('grep', 'search text', 'grep -E "${pattern}" ${file}'),
    command('awk', 'process columns', "awk '{ print $${1} }'"),
    command('sed', 'edit streams', "sed -e 's/${from}/${to}/g'"),
    command('jq', 'query JSON', "jq -r '${.field}'"),
    command('tar', 'archive files', 'tar -czf ${archive.tar.gz} ${path}'),
    command('gzip', 'compress a file', 'gzip -f ${file}'),
    command('gunzip', 'decompress a file', 'gunzip -f ${file}'),
    command('mkdir -p', 'create directories', 'mkdir -p ${dir}'),
    command('chmod', 'change permissions', 'chmod ${755} ${file}'),
    command('chown', 'change owner', 'chown ${user}:${group} ${file}'),
    command('cp -r', 'copy files', 'cp -r ${src} ${dest}'),
    command('mv', 'move or rename', 'mv ${src} ${dest}'),
    command('rm -rf', 'remove recursively', 'rm -rf ${path}'),
    command('cat', 'print a file', 'cat ${file}'),
    command('ls -la', 'list files'),
    command('cd', 'change directory', 'cd ${dir}'),
    command('export', 'set an environment variable', 'export ${NAME}=${value}'),
    command('source', 'load a script', 'source ${file}'),
    command('exit', 'exit with a status', 'exit ${0}'),
    command('sleep', 'wait seconds', 'sleep ${5}'),
    command('test', 'check a condition', 'test -f ${file}'),
    command('systemctl restart', 'restart a unit', 'systemctl restart ${unit}'),
    command('journalctl -u', 'unit logs', 'journalctl -u ${unit} -n ${100} --no-pager'),
    command('df -h', 'disk usage'),
    command('free -m', 'memory usage'),
    command('git pull', 'update the checkout'),
    keyword('set -euo pipefail', 'set -euo pipefail', 'stop on first error'),
    keyword('if', 'if ${condition}; then\n\t${}\nfi', 'if / then / fi'),
    keyword('if else', 'if ${condition}; then\n\t${}\nelse\n\t${}\nfi', 'if / else / fi'),
    keyword('for', 'for ${item} in ${list}; do\n\t${}\ndone', 'for / in / do / done'),
    keyword('while', 'while ${condition}; do\n\t${}\ndone', 'while / do / done'),
    keyword('case', 'case ${var} in\n\t${pattern}) ${} ;;\nesac', 'case / esac'),
    keyword('function', '${name}() {\n\t${}\n}', 'define a function'),
];

const ENV_VARIABLES: [string, string][] = [
    ['HOME', 'home directory'],
    ['PATH', 'executable search path'],
    ['PWD', 'current directory'],
    ['USER', 'current user'],
    ['HOSTNAME', 'machine name'],
    ['?', 'exit status of the last command'],
];

/** `$NAME` and `${NAME}`: standard variables plus any the script assigns itself. */
function shellVariableSource(context: CompletionContext): CompletionResult | null {
    const word = context.matchBefore(/\$\{?\w*/);
    if (!word) return null;
    const braced = word.text.startsWith('${');
    const defined = [...context.state.doc.toString().matchAll(/^\s*(?:export\s+)?([A-Za-z_]\w*)=/gm)].map((m) => m[1]);
    const options = [...new Set(defined)].map((name) => ({
        label: name,
        detail: 'defined here',
        type: 'variable',
        boost: 1,
    }));
    options.push(...ENV_VARIABLES.map(([label, detail]) => ({ label, detail, type: 'variable', boost: 0 })));
    return {
        from: word.from + (braced ? 2 : 1),
        validFor: /^\w*$/,
        options: options.map((option) => ({
            ...option,
            apply: braced ? `${option.label}}` : option.label,
        })),
    };
}

const HEADER_NAMES: [string, string][] = [
    ['Accept', 'response types you accept'],
    ['Authorization', 'credentials'],
    ['Content-Type', 'format of the body'],
    ['User-Agent', 'client name'],
    ['X-API-Key', 'API key'],
    ['X-Request-Id', 'correlation id'],
    ['X-Hub-Signature-256', 'webhook signature'],
    ['Cache-Control', 'caching rules'],
    ['Accept-Language', 'preferred language'],
    ['Cookie', 'cookies to send'],
    ['Origin', 'request origin'],
    ['Referer', 'previous page'],
];

const HEADER_VALUES: Record<string, string[]> = {
    'content-type': [
        'application/json',
        'application/x-www-form-urlencoded',
        'text/plain',
        'application/xml',
        'multipart/form-data',
    ],
    accept: ['application/json', 'text/plain', '*/*'],
    authorization: ['Bearer ', 'Basic ', 'Token '],
    'cache-control': ['no-cache', 'no-store', 'max-age=0'],
};

/** HTTP headers: names at the start of a line, then values that fit the name. */
function headersSource(context: CompletionContext): CompletionResult | null {
    const line = context.state.doc.lineAt(context.pos);
    const before = line.text.slice(0, context.pos - line.from);
    if (!before.includes(':')) {
        const name = /^[\w-]*$/.exec(before);
        if (!name || (!before && !context.explicit)) return null;
        return {
            from: line.from,
            validFor: /^[\w-]*$/,
            options: HEADER_NAMES.map(([label, detail]) => ({
                label,
                detail,
                type: 'property',
                apply: `${label}: `,
            })),
        };
    }
    const match = /^([\w-]+)\s*:\s*([^{]*)$/.exec(before);
    const values = match ? HEADER_VALUES[match[1].toLowerCase()] : undefined;
    if (!match || !values) return null;
    return {
        from: context.pos - match[2].length,
        options: values.map((label) => ({ label, type: 'constant' })),
    };
}

export type TemplateVariable = { label: string; detail: string };

function templateSource(variables: TemplateVariable[]) {
    return (context: CompletionContext): CompletionResult | null => {
        const open = context.matchBefore(/\{\{[\w.<> -]*/);
        if (!open || (open.from === open.to && !context.explicit)) return null;
        return {
            from: open.from,
            validFor: /^\{\{[\w.<> -]*$/,
            options: variables.map(({ label, detail }) => ({
                label: `{{${label}}}`,
                detail,
                type: 'variable',
            })),
        };
    };
}

function completionExtension(
    language: CodeLanguage,
    variables: TemplateVariable[],
    source?: CompletionSource,
): Extension {
    const sources: CompletionSource[] = source ? [source] : [];
    if (variables.length > 0) sources.push(templateSource(variables));
    if (language === 'shell') {
        const list = completeFromList(SHELL_COMPLETIONS);
        sources.push(shellVariableSource);
        sources.push((context: CompletionContext) => {
            if (context.matchBefore(/\$\{?\w*/)) return null;
            const word = context.matchBefore(/[\w.-]+/);
            if (!word && !context.explicit) return null;
            return list(context);
        });
    }
    if (language === 'headers') sources.push(headersSource);
    if (sources.length === 0) return [];
    return [
        autocompletion({ override: sources, ...completionPopupOptions }),
        completionPopupTheme,
        // Tab accepts the highlighted suggestion; with none open it keeps its normal focus behaviour.
        Prec.highest(keymap.of([{ key: 'Tab', run: acceptCompletion }])),
        // Body-level so the popup is never clipped by, or stacked under, a sheet or the expanded editor.
        tooltips({ parent: document.body }),
    ];
}

// A dialog's outside-click handling would close the sheet when a suggestion is clicked.
if (typeof document !== 'undefined') {
    document.addEventListener(
        'pointerdown',
        (event) => {
            if (event.target instanceof Element && event.target.closest('.cm-tooltip-autocomplete'))
                event.stopImmediatePropagation();
        },
        true,
    );
    // Escape dismisses an open suggestion list first, not the sheet or expanded editor around it.
    window.addEventListener(
        'keydown',
        (event) => {
            if (event.key !== 'Escape' || !document.querySelector('.cm-tooltip-autocomplete')) return;
            const editor = document.activeElement?.closest('.cm-editor');
            const view = editor instanceof HTMLElement ? EditorView.findFromDOM(editor) : null;
            if (!view) return;
            closeCompletion(view);
            event.preventDefault();
            event.stopImmediatePropagation();
        },
        true,
    );
}

export function codeExtensions(
    language: CodeLanguage,
    variables: TemplateVariable[] = [],
    completions?: CompletionSource,
    /** Picks the SQL dialect; other languages ignore it. */
    engine: StudioEngine = 'libsql',
): Extension[] {
    return [
        completionExtension(language, variables, completions),
        languageSupport(language, engine),
        indentUnit.of('  '),
        theme,
        // Listed before the shared style so it wins for quoted identifiers.
        language === 'sql' ? syntaxHighlighting(sqlHighlight) : [],
        syntaxHighlighting(highlight),
        language === 'yaml' ? yamlScalars : [],
        language === 'shell' ? syntaxHighlighting(shellHighlight) : [],
        language === 'properties' ? syntaxHighlighting(propertiesHighlight) : [],
        templatePlaceholders,
        indentGuides,
    ];
}

export const yamlLint: Extension = [linter(yamlDiagnostics), lintGutter()];
