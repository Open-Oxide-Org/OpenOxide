import { Check, Copy } from 'lucide-react';
import { type ReactNode, useEffect, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { cn } from '../../lib/utils';
import { Button } from '../ui/button';
import { TabBar } from '../ui/tab-bar';

type Client = 'claude' | 'json';

const CLIENTS: { id: Client; label: string }[] = [
    { id: 'claude', label: 'Claude Code' },
    { id: 'json', label: 'JSON' },
];

const LOCAL_HOSTS = ['localhost', '127.0.0.1', '[::1]'];

type Part = { text: string; tone?: 'muted' | 'placeholder' };

/** One displayed line; `indent` is in characters, so wrapped text hangs under its own line. */
type Line = { indent: number; parts: Part[] };

const PLACEHOLDER = 'YOUR_TOKEN';

function claudeCommand(url: string, token: string) {
    return `claude mcp add --transport http openoxide ${url} --header "Authorization: Bearer ${token}"`;
}

function jsonConfig(url: string, token: string) {
    const server = { type: 'http', url, headers: { Authorization: `Bearer ${token}` } };
    return JSON.stringify({ mcpServers: { openoxide: server } }, null, 2);
}

const muted = (text: string): Part => ({ text, tone: 'muted' });

function withPlaceholder(text: string): Part[] {
    return text
        .split(new RegExp(`(${PLACEHOLDER})`))
        .filter(Boolean)
        .map((part) => (part === PLACEHOLDER ? { text: part, tone: 'placeholder' } : { text: part }));
}

/** Broken at arguments with a trailing backslash, so selecting the text by hand still gives a command that runs. */
function claudeLines(url: string, token: string): Line[] {
    return [
        {
            indent: 0,
            parts: [{ text: 'claude mcp add ' }, muted('--transport '), { text: 'http ' }, muted('\\')],
        },
        { indent: 2, parts: [{ text: `openoxide ${url} ` }, muted('\\')] },
        { indent: 2, parts: [muted('--header '), ...withPlaceholder(`"Authorization: Bearer ${token}"`)] },
    ];
}

function jsonLines(json: string): Line[] {
    return json.split('\n').map((line) => {
        const text = line.trimStart();
        const [, key = '', value, end] = /^("[^"]*": )?(.*?)(,?)$/.exec(text) ?? [];
        const parts = value.startsWith('"') ? withPlaceholder(value) : [muted(value)];
        return { indent: line.length - text.length, parts: [muted(key), ...parts, muted(end)] };
    });
}

function CopyButton({ text, label }: { text: string; label: string }) {
    const [copied, setCopied] = useState(false);

    useEffect(() => setCopied(false), [text]);

    useEffect(() => {
        if (!copied) return;
        const timer = setTimeout(() => setCopied(false), 2000);
        return () => clearTimeout(timer);
    }, [copied]);

    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            className="ml-auto size-8 shrink-0 text-muted-foreground"
            aria-label={copied ? 'Copied' : label}
            title={copied ? 'Copied' : label}
            onClick={async () => setCopied(await copyText(text))}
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

function Panel({ children }: { children: ReactNode }) {
    return (
        <div className="w-full min-w-0 shrink-0 overflow-hidden rounded-xl border border-border/70 bg-card/40">
            {children}
        </div>
    );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
    return (
        <div className="flex min-h-12 min-w-0 items-center py-1.5 pr-3 pl-5">
            <span className="w-20 shrink-0 text-xs text-muted-foreground">{label}</span>
            {children}
        </div>
    );
}

function Snippet({ url, token }: { url: string; token: string }) {
    const [client, setClient] = useState<Client>('claude');
    const text = client === 'claude' ? claudeCommand(url, token) : jsonConfig(url, token);
    const lines = client === 'claude' ? claudeLines(url, token) : jsonLines(text);

    return (
        <>
            <Row label="Client">
                <TabBar tabs={CLIENTS} current={client} onSelect={setClient} />
                <CopyButton text={text} label={client === 'claude' ? 'Copy command' : 'Copy JSON'} />
            </Row>
            <pre
                data-testid="mcp-snippet"
                className="border-t border-border/70 bg-muted/40 px-5 py-3.5 font-mono text-xs leading-5 [overflow-wrap:anywhere] whitespace-pre-wrap text-foreground"
            >
                {lines.map(({ indent, parts }, i) => (
                    <code
                        key={i}
                        className="block"
                        style={{ paddingLeft: `${indent + 2}ch`, textIndent: `-${indent + 2}ch` }}
                    >
                        {' '.repeat(indent)}
                        {parts.map((part, j) => (
                            <span
                                key={j}
                                className={cn(
                                    part.tone === 'muted' && 'text-muted-foreground',
                                    part.tone === 'placeholder' && 'rounded-sm bg-accent ring-2 ring-accent',
                                )}
                            >
                                {part.text}
                            </span>
                        ))}
                    </code>
                ))}
            </pre>
        </>
    );
}

export function McpConnection() {
    const { url, insecure } = useEndpoint();

    return (
        <Panel>
            <div className="border-b border-border/70">
                <Row label="Endpoint">
                    <code className="min-w-0 flex-1 truncate font-mono text-xs text-foreground" title={url}>
                        {url}
                    </code>
                    <CopyButton text={url} label="Copy endpoint URL" />
                </Row>
                {insecure && (
                    <p role="alert" className="-mt-1.5 pr-5 pb-3 pl-25 text-xs text-warning">
                        Tokens are sent unencrypted over HTTP. Use HTTPS.
                    </p>
                )}
            </div>
            <Snippet url={url} token={PLACEHOLDER} />
        </Panel>
    );
}

export function McpSnippets({ token }: { token: string }) {
    const { url } = useEndpoint();

    return (
        <Panel>
            <Snippet url={url} token={token} />
        </Panel>
    );
}
