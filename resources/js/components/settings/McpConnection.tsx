import { Check, Copy } from 'lucide-react';
import { useEffect, useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { Button } from '../ui/button';
import { TabBar } from '../ui/tab-bar';

type Client = 'claude' | 'json';

const CLIENTS: { id: Client; label: string }[] = [
    { id: 'claude', label: 'Claude Code' },
    { id: 'json', label: 'JSON' },
];

const LOCAL_HOSTS = ['localhost', '127.0.0.1', '[::1]'];

function snippet(client: Client, url: string, token: string) {
    if (client === 'claude') {
        return `claude mcp add --transport http openoxide ${url} --header "Authorization: Bearer ${token}"`;
    }
    const server = { type: 'http', url, headers: { Authorization: `Bearer ${token}` } };
    return JSON.stringify({ mcpServers: { openoxide: server } }, null, 2);
}

function CopyButton({ text, label }: { text: string; label: string }) {
    const [copied, setCopied] = useState(false);

    useEffect(() => setCopied(false), [text]);

    return (
        <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-8 shrink-0"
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

export function McpEndpoint() {
    const { url, insecure } = useEndpoint();

    return (
        <div className="min-w-0">
            <div className="flex min-w-0 items-center gap-1 rounded-lg border bg-card py-1 pr-1 pl-3">
                <span className="shrink-0 text-xs text-muted-foreground">Endpoint</span>
                <code className="min-w-0 flex-1 truncate px-2 font-mono text-xs text-foreground" title={url}>
                    {url}
                </code>
                <CopyButton text={url} label="Copy endpoint URL" />
            </div>
            {insecure && (
                <p role="alert" className="pt-1.5 text-xs text-warning">
                    Tokens are sent unencrypted over HTTP. Use HTTPS.
                </p>
            )}
        </div>
    );
}

export function McpSnippets({ token = 'YOUR_TOKEN' }: { token?: string }) {
    const { url } = useEndpoint();
    const [client, setClient] = useState<Client>('claude');
    const text = snippet(client, url, token);

    return (
        <div className="flex min-w-0 flex-col gap-2">
            <TabBar tabs={CLIENTS} current={client} onSelect={setClient} />
            <div className="flex min-w-0 items-start gap-1 rounded-lg border bg-card py-1 pr-1 pl-3">
                <pre
                    data-testid="mcp-snippet"
                    className="max-h-52 min-w-0 flex-1 overflow-auto py-2 font-mono text-xs leading-5 break-all whitespace-pre-wrap text-foreground"
                >
                    {text}
                </pre>
                <CopyButton text={text} label="Copy setup snippet" />
            </div>
        </div>
    );
}
