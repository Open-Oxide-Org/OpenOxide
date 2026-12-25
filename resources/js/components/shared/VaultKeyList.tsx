import { ArrowUp, Check, Copy, Folder, KeyRound, Loader2, RotateCw } from 'lucide-react';
import { useState } from 'react';
import { copyText } from '../../lib/clipboard';
import { toast } from '../../lib/toast';
import { type ReferenceProvider, SECRET_SYNTAX, referenceTo, useSecretKeys } from '../../lib/vaultKeys';
import { Button } from '../ui/button';
import { INPUT_CLS } from './FormKit';
import { cn } from '../../lib/utils';

/** The key names a provider holds, each with its reference to copy. Values never reach the browser. */
export function VaultKeyList({ provider }: { provider: ReferenceProvider }) {
    const [path, setPath] = useState('');
    const [typedPath, setTypedPath] = useState('');
    const [secret, setSecret] = useState('');
    const [query, setQuery] = useState('');
    const [copied, setCopied] = useState('');
    const { listing, retry } = useSecretKeys(provider.id, path, secret);
    const entries = listing?.status === 'listed' ? listing.entries : [];
    const needle = query.trim().toLowerCase();
    const shown = entries.filter((entry) => entry.name.toLowerCase().includes(needle));
    const hashicorp = provider.provider_type === 'HASHICORP';

    const go = (next: { path?: string; secret?: string }) => {
        setPath(next.path ?? path);
        setSecret(next.secret ?? '');
        setQuery('');
    };

    const copy = async (reference: string) => {
        if (!(await copyText(reference))) return;
        setCopied(reference);
        toast.success('Reference copied');
        setTimeout(() => setCopied(''), 1500);
    };

    return (
        <div className="flex min-h-0 flex-1 flex-col gap-3">
            {provider.provider_type === 'INFISICAL' && (
                <input
                    value={typedPath}
                    onChange={(e) => setTypedPath(e.target.value)}
                    onKeyDown={(e) => e.key === 'Enter' && go({ path: typedPath.trim() })}
                    onBlur={() => go({ path: typedPath.trim() })}
                    aria-label="Folder"
                    placeholder="Folder (optional), e.g. /app"
                    className={cn(INPUT_CLS, 'font-mono')}
                />
            )}
            {hashicorp && (path || secret) && (
                <div className="flex items-center gap-2 text-xs">
                    <Button
                        type="button"
                        variant="ghost"
                        size="icon-sm"
                        aria-label="Up one level"
                        title="Up one level"
                        onClick={() => go({ path: secret ? path : path.split('/').slice(0, -1).join('/') })}
                    >
                        <ArrowUp className="size-3.5" />
                    </Button>
                    <span className="truncate font-mono text-muted-foreground">{secret || path}</span>
                </div>
            )}

            {listing === null && (
                <p role="status" className="flex items-center gap-2 py-6 text-xs text-muted-foreground">
                    <Loader2 className="size-3.5 animate-spin" /> Loading key names…
                </p>
            )}
            {listing && listing.status !== 'listed' && (
                <div className="space-y-3 rounded-lg border border-border p-3 text-xs leading-5">
                    <p role="alert" className={listing.status === 'failed' ? 'text-destructive' : undefined}>
                        {listing.message}
                    </p>
                    <p className="text-muted-foreground">
                        Reference format:{' '}
                        <code className="font-mono break-all text-foreground">
                            {referenceTo(provider.name, SECRET_SYNTAX[provider.provider_type] ?? '<name>')}
                        </code>
                    </p>
                    {listing.status === 'failed' && (
                        <Button type="button" variant="outline" size="sm" onClick={retry}>
                            <RotateCw className="size-3.5" /> Retry
                        </Button>
                    )}
                </div>
            )}

            {listing?.status === 'listed' && (
                <>
                    <input
                        value={query}
                        onChange={(e) => setQuery(e.target.value)}
                        aria-label="Search key names"
                        placeholder="Search key names"
                        className={INPUT_CLS}
                    />
                    <p className="text-xs text-muted-foreground" role="status">
                        {shown.length} {shown.length === 1 ? 'name' : 'names'}
                        {listing.truncated && ' · more exist than are listed here'}
                    </p>
                    <ul className="min-h-0 flex-1 overflow-y-auto">
                        {shown.map((entry) => (
                            <li
                                key={`${entry.kind}:${entry.name}`}
                                className="flex min-h-10 items-center gap-2 border-b border-border py-1"
                            >
                                {entry.kind === 'folder' ? (
                                    <Folder className="size-3.5 shrink-0 text-muted-foreground" />
                                ) : (
                                    <KeyRound className="size-3.5 shrink-0 text-muted-foreground" />
                                )}
                                {entry.reference ? (
                                    <>
                                        <span className="min-w-0 flex-1 font-mono text-xs break-all">{entry.name}</span>
                                        <Button
                                            type="button"
                                            variant="ghost"
                                            size="icon-sm"
                                            aria-label={`Copy reference to ${entry.name}`}
                                            title="Copy reference"
                                            onClick={() => void copy(entry.reference!)}
                                        >
                                            {copied === entry.reference ? (
                                                <Check className="size-3.5 text-success" />
                                            ) : (
                                                <Copy className="size-3.5" />
                                            )}
                                        </Button>
                                    </>
                                ) : (
                                    <button
                                        type="button"
                                        onClick={() =>
                                            go(entry.kind === 'folder' ? { path: entry.name } : { secret: entry.name })
                                        }
                                        className="min-w-0 flex-1 cursor-pointer py-1 text-left font-mono text-xs break-all hover:underline"
                                    >
                                        {entry.name}
                                        {entry.kind === 'folder' && '/'}
                                    </button>
                                )}
                            </li>
                        ))}
                    </ul>
                </>
            )}
        </div>
    );
}
