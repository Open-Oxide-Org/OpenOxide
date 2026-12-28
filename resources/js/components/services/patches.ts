import { useCallback, useEffect, useState } from 'react';
import { errorMessage } from '../../lib/errorMessage';
import type { DotTone } from '../ui/dot-label';
import type { ServiceDetail } from './types';

export type PatchOperation = 'create' | 'update' | 'delete';

export interface ServicePatchItem {
    id: number;
    service_id: number;
    operation: PatchOperation;
    path: string;
    size: number;
    enabled: boolean;
    created_at: string;
    updated_at: string;
}

export interface PatchContents {
    id: number;
    operation: PatchOperation;
    file_path: string;
    file_text: string;
    base_blob: string | null;
}

export const PATCH_CHANGE: Record<PatchOperation, { label: string; tone: DotTone }> = {
    create: { label: 'New', tone: 'success' },
    update: { label: 'Modified', tone: 'info' },
    delete: { label: 'Deleted', tone: 'danger' },
};

export interface PatchForm {
    path: string;
    text: string;
    /** The user asked for the file to be deleted. */
    deletes: boolean;
}

/** What the editor opened or last saved. */
export interface PatchOriginal {
    operation: PatchOperation;
    path: string;
    text: string;
}

/** One tab of the editor. `key` outlives the first save of a new patch, which gives it an `id`. */
export interface OpenPatch {
    key: number;
    id: number | null;
    /** The repository file a new patch starts from. */
    seed: string | null;
    /** The folder a new file was asked for in, ending in `/`. */
    folder: string;
    /** The file was opened to be deleted. */
    deletes: boolean;
}

export interface PatchDraft {
    original: PatchOriginal;
    form: PatchForm;
    /** Why the file's text could not be read; it can still be deleted. */
    loadError: string | null;
    crlf: boolean;
    base: string | null;
}

let lastKey = 0;
export const nextPatchKey = () => ++lastKey;

/** Unsaved edits by tab key, and the tabs by service id: looking at another tab of the service keeps both. */
export const patchDrafts = new Map<number, PatchDraft>();
export const openPatches = new Map<number, { tabs: OpenPatch[]; active: number | null }>();

export const hasUnsavedPatches = (serviceId: number) =>
    !!openPatches.get(serviceId)?.tabs.some((tab) => patchDrafts.has(tab.key));

/** For paths whose file names repeat, the fewest folders that tell them apart. */
export function folderHints(paths: string[]): Map<string, string> {
    const hints = new Map<string, string>();
    const tail = (path: string, folders: number) => path.split('/').slice(-1 - folders);
    for (const path of paths) {
        const same = paths.filter((other) => other !== path && tail(other, 0)[0] === tail(path, 0)[0]);
        if (same.length === 0) continue;
        let folders = 1;
        const clash = (other: string) => tail(other, folders).join('/') === tail(path, folders).join('/');
        while (same.some(clash)) folders += 1;
        hints.set(path, tail(path, folders).slice(0, -1).join('/') || '/');
    }
    return hints;
}

/** CodeMirror works in `\n`; a CRLF file is turned back on save. */
export const toEditor = (text: string) => text.replace(/\r\n?/g, '\n');

/** Whether this patch targets the `.env` beside the compose file, which deployments overwrite. */
export function replacedByVariables(service: Pick<ServiceDetail, 'kind' | 'build_path'>, path: string): boolean {
    if (service.kind !== 'compose') return false;
    const file = (service.build_path ?? '').replace(/^(\.\/)+/, '').replace(/^\/+|\/+$/g, '');
    const folder = file.includes('/') ? file.slice(0, file.lastIndexOf('/') + 1) : '';
    return path === `${folder}.env`;
}

export interface SourceFile {
    path: string;
    blob: string;
    size: number;
}

export interface SourceListing {
    files: SourceFile[];
    truncated: boolean;
    /** Why there is nothing to list. */
    unavailable: string | null;
}

export interface SourceFileContents extends SourceFile {
    content: string;
}

async function readJson<T>(url: string, signal: AbortSignal): Promise<T> {
    const response = await fetch(url, { headers: { Accept: 'application/json' }, credentials: 'same-origin', signal });
    if (!response.ok) {
        const body: { errors?: Record<string, string[]> } = await response.json().catch(() => ({}));
        throw new Error(body.errors?.file_path?.[0] ?? `The server answered ${response.status}.`);
    }
    return response.json();
}

export const fetchPatch = (id: number, signal: AbortSignal) =>
    readJson<PatchContents>(`/service-patches/${id}`, signal);

export const fetchSourceFile = (serviceId: number, path: string, signal: AbortSignal) =>
    readJson<SourceFileContents>(
        `/services/${serviceId}/source-files/content?file_path=${encodeURIComponent(path)}`,
        signal,
    );

/** What the user's edits amount to. The path it was opened with keeps its operation. */
export function patchOperation(
    form: Pick<PatchForm, 'path' | 'deletes'>,
    original: Pick<PatchOriginal, 'operation' | 'path'>,
    listing: SourceListing | null,
): PatchOperation {
    if (form.deletes) return 'delete';
    if (form.path === original.path && original.operation !== 'delete') return original.operation;
    return listing?.files.some((file) => file.path === form.path) ? 'update' : 'create';
}

/** The repository's file list; `null` while it is being read. */
export function useSourceFiles(serviceId: number) {
    const [listing, setListing] = useState<SourceListing | null>(null);
    const [attempt, setAttempt] = useState(0);

    useEffect(() => {
        const controller = new AbortController();
        setListing(null);
        readJson<SourceListing>(`/services/${serviceId}/source-files`, controller.signal)
            .then(setListing)
            .catch((failure: unknown) => {
                if (!controller.signal.aborted)
                    setListing({ files: [], truncated: false, unavailable: errorMessage(failure) });
            });
        return () => controller.abort();
    }, [serviceId, attempt]);

    return { listing, reload: useCallback(() => setAttempt((n) => n + 1), []) };
}

export interface RepoRow {
    path: string;
    name: string;
    depth: number;
    folder: boolean;
}

type Folder = Map<string, Folder | null>;

/** The paths as folders holding folders and, as `null`, files. */
export function repoTree(files: Pick<SourceFile, 'path'>[]): Folder {
    const root: Folder = new Map();
    for (const { path } of files) {
        const parts = path.split('/');
        let folder = root;
        for (const part of parts.slice(0, -1)) {
            let next = folder.get(part);
            if (!next) folder.set(part, (next = new Map()));
            folder = next;
        }
        folder.set(parts[parts.length - 1], null);
    }
    return root;
}

/** The rows on show: folders first, and only what is inside the open ones. */
export function repoRows(tree: Folder, open: Set<string>): RepoRow[] {
    const rows: RepoRow[] = [];
    const walk = (folder: Folder, prefix: string, depth: number) => {
        const entries = [...folder].sort(([a, inA], [b, inB]) => Number(!inA) - Number(!inB) || a.localeCompare(b));
        for (const [name, inside] of entries) {
            const path = prefix + name;
            rows.push({ path, name, depth, folder: !!inside });
            if (inside && open.has(path)) walk(inside, `${path}/`, depth + 1);
        }
    };
    walk(tree, '', 0);
    return rows;
}
