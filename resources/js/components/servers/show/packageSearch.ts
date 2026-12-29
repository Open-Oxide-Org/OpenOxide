import { useEffect, useState } from 'react';
import { getJson } from './systemd/useSystemd';

export interface PackageCandidate {
    name: string;
    summary: string;
}

type Answer = { state: 'ready'; report: PackageCandidate[] } | { state: 'unavailable'; reason: string };

const DEBOUNCE_MS = 250;

/** The same spelling the panel accepts; anything else is not asked about. */
export const isSearchable = (text: string) => /^[A-Za-z0-9_][A-Za-z0-9._+-]{1,63}$/.test(text);

/** The next highlighted row; -1 is the input itself, so Enter there still submits what was typed. */
export function moveHighlight(current: number, key: 'ArrowUp' | 'ArrowDown', count: number): number {
    if (count === 0) return -1;
    if (key === 'ArrowDown') return current >= count - 1 ? 0 : current + 1;
    return current <= 0 ? count - 1 : current - 1;
}

export function findPackages(serverId: number, query: string, signal: AbortSignal): Promise<PackageCandidate[]> {
    const url = `/servers/${serverId}/packages/search?q=${encodeURIComponent(query)}`;
    return getJson<Answer>(url, signal).then((answer) => (answer.state === 'ready' ? answer.report : []));
}

/** Waits for a pause in typing; a newer query aborts the older request, so a late reply is dropped. */
export function searchAfterPause(
    query: string,
    find: (query: string, signal: AbortSignal) => Promise<PackageCandidate[]>,
    found: (matches: PackageCandidate[]) => void,
): () => void {
    const abort = new AbortController();
    const settle = (matches: PackageCandidate[]) => {
        if (!abort.signal.aborted) found(matches);
    };
    const timer = setTimeout(() => {
        find(query, abort.signal).then(settle, () => settle([]));
    }, DEBOUNCE_MS);
    return () => {
        clearTimeout(timer);
        abort.abort();
    };
}

/** Suggestions for what is typed. A failed search is just no suggestions. */
export function usePackageSearch(serverId: number, text: string, enabled: boolean) {
    const [matches, setMatches] = useState<PackageCandidate[]>([]);
    const [searching, setSearching] = useState(false);
    const query = text.trim();
    const wanted = enabled && isSearchable(query);

    useEffect(() => {
        if (!wanted) {
            setMatches([]);
            setSearching(false);
            return;
        }
        setSearching(true);
        return searchAfterPause(
            query,
            (asked, signal) => findPackages(serverId, asked, signal),
            (next) => {
                setMatches(next);
                setSearching(false);
            },
        );
    }, [serverId, query, wanted]);

    return { matches: wanted ? matches : [], searching: wanted && searching };
}

type Listed = { state: 'ready'; report: { packages: { name: string }[] } } | { state: 'unavailable'; reason: string };

/**
 * Which of `names` the host already has, from the panel's cached list of installed packages.
 * `null` while asking; `known` is false when the panel cannot say.
 */
export function useInstalledNames(serverId: number, names: string[], enabled: boolean) {
    const asked = names.join(',');
    const [answer, setAnswer] = useState<{ asked: string; installed: Set<string>; known: boolean } | null>(null);

    useEffect(() => {
        if (!enabled || !asked) return;
        // Reopening asks again: something may have been installed or removed since.
        setAnswer(null);
        const abort = new AbortController();
        const url = `/servers/${serverId}/packages?names=${encodeURIComponent(asked)}`;
        const settle = (installed: string[], known: boolean) => {
            if (!abort.signal.aborted) setAnswer({ asked, installed: new Set(installed), known });
        };
        getJson<Listed>(url, abort.signal).then(
            (listed) =>
                listed.state === 'ready'
                    ? settle(
                          listed.report.packages.map((entry) => entry.name),
                          true,
                      )
                    : settle([], false),
            () => settle([], false),
        );
        return () => abort.abort();
    }, [serverId, asked, enabled]);

    return answer?.asked === asked ? answer : null;
}
