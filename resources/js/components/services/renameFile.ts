import { router } from '@inertiajs/react';
import { errorMessage } from '../../lib/errorMessage';
import { fetchPatch, fetchSourceFile, type PatchOperation, type ServicePatchItem } from './patches';

/** Why `path` cannot be called `name`, by the rules patches are saved under; `null` when it can. */
export function renameError(path: string, name: string, taken: (path: string) => boolean): string | null {
    if (!name) return 'Enter a file name.';
    if (name === '.' || name === '..') return 'Enter a file name.';
    if (/[/\\\p{Cc}]/u.test(name)) return 'A name cannot contain slashes or control characters.';
    if (name.toLowerCase() === '.git') return 'Files cannot be called `.git`.';
    const to = renamed(path, name);
    if (new TextEncoder().encode(to).length > 255) return 'The path is longer than 255 bytes.';
    return to !== path && taken(to) ? `${name} already exists here.` : null;
}

export const renamed = (path: string, name: string) => path.slice(0, path.lastIndexOf('/') + 1) + name;

interface PatchBody {
    operation: PatchOperation;
    file_path: string;
    file_text: string | null;
    base_blob: string | null;
}

/** Resolves with the service's patches afterwards. */
function send(method: 'post' | 'patch' | 'delete', url: string, data?: PatchBody): Promise<ServicePatchItem[]> {
    return new Promise((resolve, reject) => {
        router.visit(url, {
            method,
            data: data && { ...data },
            preserveScroll: true,
            preserveState: true,
            preserveUrl: true,
            onSuccess: (page) => resolve(page.props.patches as ServicePatchItem[]),
            onError: (errors) => reject(new Error(Object.values(errors)[0])),
            // Settled already unless the request never got a usable answer.
            onFinish: () => reject(new Error('The server did not answer as expected.')),
        });
    });
}

/**
 * Gives a file another path and returns the id of the patch that holds it there. A file only a patch adds just
 * moves; one from the repository is added at the new path and deleted at the old one, or left as it was.
 */
export async function renameFile(
    serviceId: number,
    patch: ServicePatchItem | undefined,
    path: string,
    to: string,
): Promise<number> {
    const { signal } = new AbortController();
    const file = patch ? await fetchPatch(patch.id, signal) : await fetchSourceFile(serviceId, path, signal);
    const text = 'file_text' in file ? file.file_text : file.content;
    const blob = 'file_text' in file ? file.base_blob : file.blob;
    const added: PatchBody = { operation: 'create', file_path: to, file_text: text, base_blob: null };

    if (patch?.operation === 'create') {
        await send('patch', `/service-patches/${patch.id}`, added);
        return patch.id;
    }

    const saved = await send('post', `/services/${serviceId}/patches`, added);
    const id = saved.find((item) => item.path === to)!.id;
    const removed: PatchBody = { operation: 'delete', file_path: path, file_text: null, base_blob: blob };
    try {
        if (patch) await send('patch', `/service-patches/${patch.id}`, removed);
        else await send('post', `/services/${serviceId}/patches`, removed);
    } catch (failure) {
        await send('delete', `/service-patches/${id}`).catch(() => {
            throw new Error(`${errorMessage(failure)} ${to} was already added; delete it to undo that.`);
        });
        throw failure;
    }
    return id;
}
