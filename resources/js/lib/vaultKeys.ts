import { useEffect, useState } from 'react';

export type VaultEntry = { name: string; kind: 'key' | 'folder' | 'secret'; reference?: string };

export type VaultListing =
    | { status: 'listed'; entries: VaultEntry[]; truncated: boolean }
    | { status: 'unsupported' | 'failed'; message: string };

export type ReferenceProvider = { id: number; name: string; provider_type: string };

export async function fetchJson<T>(url: string): Promise<T> {
    const response = await fetch(url, {
        headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
        credentials: 'same-origin',
        cache: 'no-store',
    });
    if (response.status === 429) throw new Error('Too many requests. Wait a minute and try again.');
    if (!response.ok) throw new Error(`The request failed with HTTP ${response.status}.`);
    return response.json();
}

/** The key names of a provider; `secret` asks for the fields of one HashiCorp secret. Null while loading. */
export function useSecretKeys(providerId: number | null, path: string, secret: string) {
    const [loaded, setLoaded] = useState<{ url: string; listing: VaultListing } | null>(null);
    const [attempt, setAttempt] = useState(0);
    const query = new URLSearchParams();
    if (path) query.set('path', path);
    if (secret) query.set('secret', secret);
    const url = providerId === null ? '' : `/vault-providers/${providerId}/secret-keys?${query}`;

    useEffect(() => {
        if (!url) return;
        let cancelled = false;
        setLoaded(null);
        void fetchJson<VaultListing>(url)
            .catch((error: Error): VaultListing => ({ status: 'failed', message: error.message }))
            .then((listing) => !cancelled && setLoaded({ url, listing }));
        return () => {
            cancelled = true;
        };
    }, [url, attempt]);

    return { listing: loaded?.url === url ? loaded.listing : null, retry: () => setAttempt((n) => n + 1) };
}

/** What follows the provider's name in a reference typed by hand. */
export const SECRET_SYNTAX: Record<string, string> = {
    HASHICORP: '<path>:<field>',
    DOPPLER: '<KEY>',
    INFISICAL: '<KEY>',
    AWS: '<secret>:<field>',
    AWS_PARAMETER_STORE: '</path/name>',
    AZURE: '<secret-name>',
    SCALEWAY: '<folder>/<name>:<field>',
    PHASE: '<KEY>',
};

/** Providers whose secrets may be JSON, so a reference can name one field of them. */
export const HAS_JSON_FIELDS = new Set(['AWS', 'SCALEWAY']);

export const referenceTo = (provider: string, secret: string) => `\${{vault.${provider}.${secret}}}`;

export const withField = (reference: string, field: string) =>
    field.trim() ? `${reference.slice(0, -2)}:${field.trim()}}}` : reference;
