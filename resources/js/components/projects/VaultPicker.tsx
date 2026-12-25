import { Link } from '@inertiajs/react';
import { X } from 'lucide-react';
import { type KeyboardEvent, useEffect, useState } from 'react';
import {
    HAS_JSON_FIELDS,
    type ReferenceProvider,
    SECRET_SYNTAX,
    type VaultEntry,
    fetchJson,
    referenceTo,
    useSecretKeys,
    withField,
} from '../../lib/vaultKeys';
import { cn } from '../../lib/utils';
import { vaultBrand } from '../../lib/vaultBrands';
import { BrandIcon } from '../shared/BrandIcon';
import { INPUT_CLS } from '../shared/FormKit';
import { Button } from '../ui/button';
import { SearchSelect } from '../ui/search-select';

const entryId = (entry: VaultEntry) => `${entry.kind}:${entry.name}`;

// Inside a form, Enter in these inputs would save.
const keepEnter = (e: KeyboardEvent) => e.key === 'Enter' && e.preventDefault();

/** Picks a provider and one of its key names, and hands back the reference the deploy resolves. */
export function VaultPicker({
    projectId,
    target,
    onInsert,
    onClose,
}: {
    projectId: number;
    /** The variable being filled; null adds a new one. */
    target: string | null;
    onInsert: (reference: string, keyName: string) => void;
    onClose: () => void;
}) {
    const [providers, setProviders] = useState<ReferenceProvider[] | null>(null);
    const [failed, setFailed] = useState('');
    const [providerId, setProviderId] = useState('');
    const [path, setPath] = useState('');
    const [typedPath, setTypedPath] = useState('');
    const [secret, setSecret] = useState('');
    const [picked, setPicked] = useState('');
    const [field, setField] = useState('');
    const [manual, setManual] = useState('');

    useEffect(() => {
        let cancelled = false;
        fetchJson<ReferenceProvider[]>(`/vault-reference-providers?project=${projectId}`)
            .then((loaded) => {
                if (cancelled) return;
                setProviders(loaded);
                if (loaded.length === 1) setProviderId(String(loaded[0].id));
            })
            .catch((error: Error) => !cancelled && setFailed(error.message));
        return () => {
            cancelled = true;
        };
    }, [projectId]);

    const provider = providers?.find((p) => String(p.id) === providerId) ?? null;
    const { listing, retry } = useSecretKeys(provider?.id ?? null, path, secret);
    const entries = listing?.status === 'listed' ? listing.entries : [];
    const entry = entries.find((e) => entryId(e) === picked);
    const type = provider?.provider_type ?? '';

    const reset = () => {
        setPicked('');
        setField('');
        setManual('');
    };

    const choose = (id: string) => {
        const next = entries.find((e) => entryId(e) === id);
        reset();
        if (next?.kind === 'folder') setPath(next.name);
        else if (next?.kind === 'secret') setSecret(next.name);
        else setPicked(id);
    };

    const reference = manual.trim()
        ? provider && referenceTo(provider.name, manual.trim())
        : entry?.reference && withField(entry.reference, field);
    const keyName = (manual.trim() || entry?.name || '')
        .split(/[/:]/)
        .filter(Boolean)
        .pop()
        ?.toUpperCase()
        .replace(/[^A-Z0-9_]+/g, '_');

    return (
        <div
            role="group"
            aria-label="Pick from Vault"
            className="flex max-h-[60%] shrink-0 flex-col gap-2 overflow-y-auto border-b border-border bg-muted/30 p-3"
        >
            <div className="flex items-center gap-2">
                <p className="min-w-0 flex-1 truncate text-xs font-medium">
                    Pick from Vault{target && <span className="font-mono text-muted-foreground"> → {target}</span>}
                </p>
                <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Close Vault picker"
                    title="Close"
                    onClick={onClose}
                >
                    <X className="size-3.5" />
                </Button>
            </div>

            {failed && (
                <p role="alert" className="text-xs text-destructive">
                    {failed}
                </p>
            )}
            {!failed && providers === null && <p className="text-xs text-muted-foreground">Loading providers…</p>}
            {providers?.length === 0 && (
                <p className="text-xs leading-5 text-muted-foreground">
                    No vault provider of yours can be used in this project.{' '}
                    <Link href="/vault-providers" className="text-foreground underline">
                        Vault Providers
                    </Link>
                </p>
            )}

            {!!providers?.length && (
                <SearchSelect
                    aria-label="Vault provider"
                    placeholder="Choose a provider"
                    searchPlaceholder="Search providers…"
                    searchable
                    value={providerId}
                    onValueChange={(id) => {
                        setProviderId(id);
                        setPath('');
                        setTypedPath('');
                        setSecret('');
                        reset();
                    }}
                    options={providers.map((p) => ({
                        value: String(p.id),
                        label: p.name,
                        detail: p.provider_type,
                        // Keyed so one logo that failed to load does not stick to the next selection.
                        icon: <BrandIcon key={p.provider_type} brand={vaultBrand(p.provider_type)} />,
                    }))}
                />
            )}

            {provider && type === 'INFISICAL' && (
                <input
                    value={typedPath}
                    onChange={(e) => setTypedPath(e.target.value)}
                    onKeyDown={keepEnter}
                    onBlur={() => {
                        if (typedPath.trim() === path) return;
                        setPath(typedPath.trim());
                        reset();
                    }}
                    aria-label="Folder"
                    placeholder="Folder (optional), e.g. /app"
                    className={cn(INPUT_CLS, 'font-mono')}
                />
            )}

            {provider && (path || secret) && type === 'HASHICORP' && (
                <button
                    type="button"
                    onClick={() => {
                        if (!secret) setPath(path.split('/').slice(0, -1).join('/'));
                        setSecret('');
                        reset();
                    }}
                    className="cursor-pointer self-start font-mono text-xs break-all text-muted-foreground hover:text-foreground"
                >
                    ↑ {secret || path}
                </button>
            )}

            {provider && listing === null && <p className="text-xs text-muted-foreground">Loading key names…</p>}
            {provider && listing?.status === 'listed' && (
                <SearchSelect
                    aria-label="Secret key"
                    placeholder={type === 'HASHICORP' && !secret ? 'Choose a secret path' : 'Choose a key'}
                    searchPlaceholder="Search key names…"
                    emptyText="No matching key."
                    searchable
                    value={picked}
                    onValueChange={choose}
                    options={entries.map((e) => ({
                        value: entryId(e),
                        label: e.kind === 'folder' ? `${e.name}/` : e.name,
                    }))}
                />
            )}
            {listing?.status === 'listed' && listing.truncated && (
                <p className="text-xs text-muted-foreground">More keys exist than are listed. Type the name below.</p>
            )}
            {listing && listing.status !== 'listed' && (
                <p role="alert" className={cn('text-xs leading-5', listing.status === 'failed' && 'text-destructive')}>
                    {listing.message}{' '}
                    {listing.status === 'failed' && (
                        <button type="button" onClick={retry} className="cursor-pointer underline">
                            Retry
                        </button>
                    )}
                </p>
            )}

            {entry && !manual && HAS_JSON_FIELDS.has(type) && (
                <input
                    value={field}
                    onChange={(e) => setField(e.target.value)}
                    onKeyDown={keepEnter}
                    aria-label="JSON field"
                    placeholder="JSON field (optional)"
                    className={cn(INPUT_CLS, 'font-mono')}
                />
            )}

            {provider && (
                <>
                    <input
                        value={manual}
                        onChange={(e) => setManual(e.target.value)}
                        onKeyDown={keepEnter}
                        aria-label="Secret name"
                        placeholder={`Or type it: ${SECRET_SYNTAX[type] ?? '<name>'}`}
                        className={cn(INPUT_CLS, 'font-mono')}
                    />
                    <div className="flex flex-wrap items-center justify-end gap-2">
                        {reference && (
                            <code className="min-w-0 flex-1 font-mono text-[11px] break-all">{reference}</code>
                        )}
                        <Button
                            type="button"
                            size="sm"
                            disabled={!reference}
                            onClick={() => reference && onInsert(reference, keyName ?? '')}
                        >
                            Insert
                        </Button>
                    </div>
                </>
            )}
        </div>
    );
}
