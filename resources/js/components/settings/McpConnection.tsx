import { Bot, Braces, Check, Copy } from 'lucide-react';
import { Fragment, useEffect, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { cn } from '../../lib/utils';
import { HighlightedTokens, JSON_DOCUMENT, type Kind, scan, type Token } from '../services/queryHighlight';
import { type Brand, BrandIcon } from '../shared/BrandIcon';
import { Button } from '../ui/button';
import { SearchSelect } from '../ui/search-select';

type Format = 'command' | 'json' | 'toml';

interface Client {
    id: string;
    label: string;
    brand: Brand;
    format: Format;
    /** The config file the snippet goes in; commands write their own. */
    file?: string;
    snippet: (url: string, token: string) => string;
}

const LOCAL_HOSTS = ['localhost', '127.0.0.1', '[::1]'];

const PLACEHOLDER = 'YOUR_TOKEN';

const json = (value: unknown) => JSON.stringify(value, null, 2);
const headers = (token: string) => ({ Authorization: `Bearer ${token}` });

const CLIENTS: Client[] = [
    {
        id: 'claude',
        label: 'Claude Code',
        brand: { slug: 'claude-code', fallback: Bot },
        format: 'command',
        snippet: (url, token) =>
            `claude mcp add --transport http openoxide ${url} --header "Authorization: Bearer ${token}"`,
    },
    {
        id: 'codex',
        label: 'Codex',
        brand: { slug: 'openai', dark: true, fallback: Bot },
        format: 'toml',
        // `codex mcp add` can only read a token from an environment variable.
        file: '~/.codex/config.toml',
        snippet: (url, token) =>
            `[mcp_servers.openoxide]\nurl = "${url}"\nhttp_headers = { Authorization = "Bearer ${token}" }`,
    },
    {
        id: 'antigravity',
        label: 'Antigravity',
        brand: { slug: 'google-antigravity', fallback: Bot },
        format: 'command',
        // Its flags have to come before the server name.
        snippet: (url, token) => `agy mcp add --header "Authorization: Bearer ${token}" openoxide ${url}`,
    },
    {
        id: 'cursor',
        label: 'Cursor',
        // The default Cursor mark is near-white, so it would vanish on light surfaces.
        brand: { src: 'https://thesvg.org/icons/cursor/light.svg', mono: true, fallback: Bot },
        format: 'json',
        file: '.cursor/mcp.json',
        snippet: (url, token) => json({ mcpServers: { openoxide: { url, headers: headers(token) } } }),
    },
    {
        id: 'vscode',
        label: 'VS Code',
        brand: { slug: 'visual-studio-code', fallback: Bot },
        format: 'json',
        file: '.vscode/mcp.json',
        snippet: (url, token) => json({ servers: { openoxide: { type: 'http', url, headers: headers(token) } } }),
    },
    {
        id: 'json',
        label: 'JSON',
        brand: { fallback: Braces },
        format: 'json',
        snippet: (url, token) => json({ mcpServers: { openoxide: { type: 'http', url, headers: headers(token) } } }),
    },
];

const COPY_LABELS: Record<Format, string> = { command: 'Copy command', json: 'Copy JSON', toml: 'Copy TOML' };

const GRAMMARS: Record<Format, { pattern: RegExp; kinds: Kind[] }> = {
    // The program, its subcommands, flags, then quoted arguments and URLs.
    command: {
        pattern: /(^\S+)|((?<=^\S+ )mcp add)|((?<=\s)--[\w-]+)|("[^"]*"|https?:\/\/\S+)/g,
        kinds: ['keyword', 'type', 'key', 'string'],
    },
    json: JSON_DOCUMENT,
    // Table names, keys, strings, then punctuation.
    toml: {
        pattern: /((?<=^\[)[^\]]+)|([\w-]+(?=\s*=))|("[^"]*")|([[\]{}=,])/gm,
        kinds: ['type', 'key', 'string', 'punctuation'],
    },
};

/** The pieces a narrow snippet may break between, so a flag stays with its value. */
const UNITS: Record<Format, RegExp> = {
    command: /^\S+ mcp add|--header "\S+ Bearer|--\S+ \S+|\S+/g,
    json: /\S+/g,
    toml: /\S+/g,
};

/** Marks the part of a string the reader has to replace. */
function markPlaceholder(token: Token): Token[] {
    if (token.kind !== 'string') return [token];
    return token.text
        .split(new RegExp(`(${PLACEHOLDER})`))
        .filter(Boolean)
        .map((text) => ({ text, kind: text === PLACEHOLDER ? 'fillIn' : 'string' }));
}

function useCopy(text: string) {
    const [copied, setCopied] = useState(false);

    useEffect(() => setCopied(false), [text]);

    useEffect(() => {
        if (!copied) return;
        const timer = setTimeout(() => setCopied(false), 2000);
        return () => clearTimeout(timer);
    }, [copied]);

    return { copied, copy: async () => setCopied(await copyText(text)) };
}

function CopyButton({
    text,
    label,
    variant = 'ghost',
    className,
}: {
    text: string;
    label: string;
    variant?: 'ghost' | 'outline';
    className?: string;
}) {
    const { copied, copy } = useCopy(text);

    return (
        <Button
            type="button"
            variant={variant}
            size="icon"
            className={cn('ml-auto size-8 shrink-0 text-muted-foreground', className)}
            aria-label={copied ? 'Copied' : label}
            title={copied ? 'Copied' : label}
            onClick={copy}
        >
            {copied ? <Check className="text-success" /> : <Copy />}
        </Button>
    );
}

/** The panel is reached by several hosts, so the address in the browser is the one to give a client. */
function useEndpoint() {
    const [endpoint, setEndpoint] = useState({ url: '/mcp', insecure: false });

    useEffect(() => {
        const { origin, protocol, hostname } = window.location;
        setEndpoint({ url: `${origin}/mcp`, insecure: protocol === 'http:' && !LOCAL_HOSTS.includes(hostname) });
    }, []);

    return endpoint;
}

function useSnippet(url: string, token: string) {
    const [id, setId] = useState(CLIENTS[0].id);
    const client = CLIENTS.find((option) => option.id === id) ?? CLIENTS[0];
    const text = client.snippet(url, token);

    return {
        client,
        setId,
        text,
        tokens: scan(text, GRAMMARS[client.format]).flatMap(markPlaceholder),
        copyLabel: COPY_LABELS[client.format],
    };
}

function TargetFile({ file, className }: { file: string; className?: string }) {
    return (
        <p data-testid="mcp-file" className={cn('text-xs leading-5 text-muted-foreground', className)}>
            Add to <code className="font-mono">{file}</code>
        </p>
    );
}

function sliceTokens(tokens: Token[], from: number, to: number): Token[] {
    let end = 0;
    return tokens.flatMap((token) => {
        const start = end;
        end += token.text.length;
        const text = token.text.slice(Math.max(0, from - start), Math.max(0, to - start));
        return text ? [{ ...token, text }] : [];
    });
}

/** Wraps between units with a hanging indent. The breaks are visual only, so selected text stays on one line. */
function WrappedCode({ text, tokens, units }: { text: string; tokens: Token[]; units: RegExp }) {
    let offset = 0;

    return text.split('\n').map((line, index) => {
        const start = offset;
        offset += line.length + 1;
        const indent = line.length - line.trimStart().length + 2;
        let last = 0;

        return (
            <code key={index} className="block" style={{ paddingLeft: `${indent}ch`, textIndent: `-${indent}ch` }}>
                {[...line.matchAll(units)].map((unit) => {
                    const gap = line.slice(last, unit.index);
                    last = unit.index + unit[0].length;
                    return (
                        <Fragment key={unit.index}>
                            {gap}
                            <span className="inline-block max-w-full indent-0 [overflow-wrap:anywhere]">
                                <HighlightedTokens tokens={sliceTokens(tokens, start + unit.index, start + last)} />
                            </span>
                        </Fragment>
                    );
                })}
            </code>
        );
    });
}

/** The URL is its own copy target; on narrow screens, where it is hidden, the word "Endpoint" is. */
function EndpointCopy({ url }: { url: string }) {
    const { copied, copy } = useCopy(url);

    return (
        <button
            type="button"
            aria-label={copied ? 'Endpoint URL copied' : 'Copy endpoint URL'}
            title="Click to copy endpoint URL"
            onClick={copy}
            className="group/endpoint flex min-w-0 cursor-pointer items-center gap-2 rounded-sm text-xs text-muted-foreground decoration-muted-foreground/60 underline-offset-4 outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
        >
            <span
                className={cn(
                    'shrink-0',
                    copied
                        ? 'text-success'
                        : 'max-xl:underline max-xl:decoration-dotted max-xl:group-hover/endpoint:text-foreground',
                )}
            >
                {copied ? 'Copied' : 'Endpoint'}
            </span>
            <code className="hidden min-w-0 truncate font-mono transition-colors duration-150 group-hover/endpoint:text-foreground group-hover/endpoint:underline xl:block">
                {url}
            </code>
        </button>
    );
}

/** Shares the token table's header tint and hairlines, so the two read as one set. */
const STRIP = 'border-b border-border/70 bg-[color-mix(in_srgb,var(--foreground)_3%,var(--background))]';

export function McpConnection() {
    const { url, insecure } = useEndpoint();
    const { client, setId, text, tokens, copyLabel } = useSnippet(url, PLACEHOLDER);

    return (
        <div className="w-full min-w-0 shrink-0 overflow-hidden rounded-xl border border-border/70 bg-card/40">
            <div className="flex h-10 min-w-0">
                <div
                    role="tablist"
                    aria-label="Client"
                    className="flex min-w-0 overflow-x-auto overflow-y-hidden [scrollbar-width:none]! xl:shrink-0"
                >
                    {CLIENTS.map(({ id, label, brand }) => (
                        <button
                            key={id}
                            type="button"
                            role="tab"
                            aria-selected={client.id === id}
                            onClick={(event) => {
                                setId(id);
                                event.currentTarget.scrollIntoView({ block: 'nearest', inline: 'nearest' });
                            }}
                            className={cn(
                                'group/tab flex shrink-0 cursor-pointer items-center gap-2 border-r border-border/70 px-4 text-xs font-medium transition-colors duration-150 outline-none focus-visible:ring-2 focus-visible:ring-ring/40 focus-visible:ring-inset sm:px-5',
                                client.id === id
                                    ? 'text-foreground'
                                    : cn(STRIP, 'text-muted-foreground hover:text-foreground'),
                            )}
                        >
                            <BrandIcon
                                brand={brand}
                                className={cn(
                                    'size-3.5 transition-opacity duration-150',
                                    client.id !== id && 'opacity-60 group-hover/tab:opacity-100',
                                )}
                            />
                            {label}
                        </button>
                    ))}
                </div>
                <div
                    className={cn(
                        STRIP,
                        'flex flex-1 items-center justify-end pr-4 pl-3 max-xl:shrink-0 sm:pr-6.5 xl:min-w-0',
                    )}
                >
                    <EndpointCopy url={url} />
                </div>
            </div>
            <div className="flex min-w-0 items-start gap-2 pr-2 sm:pr-4.5">
                <div className="min-w-0 flex-1 py-3">
                    {client.file && <TargetFile file={client.file} className="pb-2 pl-4 sm:pl-5" />}
                    <pre
                        key={client.id}
                        data-testid="mcp-snippet"
                        className="overflow-x-auto pl-4 font-mono text-xs leading-5 whitespace-pre text-foreground sm:pl-5"
                    >
                        <code>
                            <HighlightedTokens tokens={tokens} />
                        </code>
                    </pre>
                </div>
                <CopyButton text={text} label={copyLabel} className="mt-1.5" />
            </div>
            {insecure && (
                <p role="alert" className="border-t border-border/70 px-4 py-2 text-xs text-warning sm:px-5">
                    Tokens are sent unencrypted over HTTP. Use HTTPS.
                </p>
            )}
        </div>
    );
}

/** Shown once, straight after a token is created: the setup snippets with the real token filled in. */
export function McpIssuedToken({ token }: { token: string }) {
    const { url } = useEndpoint();
    const { client, setId, text, tokens, copyLabel } = useSnippet(url, token);

    return (
        <div className="flex flex-col gap-4">
            <p role="status" className="text-xs leading-5 text-muted-foreground">
                <span className="font-medium text-foreground">Copy this to connect.</span> The token is shown only once.
            </p>
            <div className="flex items-center gap-2">
                <SearchSelect
                    className="min-w-0 flex-1"
                    aria-label="Client"
                    value={client.id}
                    options={CLIENTS.map(({ id, label, brand }) => ({
                        value: id,
                        label,
                        icon: <BrandIcon brand={brand} />,
                    }))}
                    onValueChange={setId}
                />
                <CopyButton text={text} label={copyLabel} variant="outline" className="size-9" />
            </div>
            <div className="rounded-lg bg-muted/60 px-2.5 py-3.5 sm:px-3">
                {client.file && <TargetFile file={client.file} className="pb-2" />}
                <pre
                    data-testid="mcp-snippet"
                    className="font-mono text-[11px] leading-5 whitespace-pre-wrap text-foreground sm:text-xs sm:leading-6"
                >
                    <WrappedCode text={text} tokens={tokens} units={UNITS[client.format]} />
                </pre>
            </div>
            <div className="flex min-w-0 items-center gap-3 pl-2.5 sm:pl-3">
                <span className="shrink-0 text-xs text-muted-foreground">Token</span>
                <code
                    data-testid="issued-token"
                    className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground"
                >
                    {token}
                </code>
                <CopyButton text={token} label="Copy token" />
            </div>
        </div>
    );
}
