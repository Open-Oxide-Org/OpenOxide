import { type DirectoryListing, type FileEntry, FileRequestError, type FilesApi } from '../files/api';

/** `path` with `.`, `..` and empty parts resolved. */
function normalize(path: string): string {
    const parts: string[] = [];
    for (const part of path.split('/')) {
        if (part === '..') parts.pop();
        else if (part && part !== '.') parts.push(part);
    }
    return `/${parts.join('/')}`;
}

/**
 * `api` seen from inside one folder: paths going in and out are relative to `root`.
 * It keeps the view to that folder; the server still lets an administrator read everything.
 */
export function scopedFilesApi(api: FilesApi, root: string): FilesApi {
    const base = normalize(root);
    // Where the folder really is, known once it has been listed.
    let real = base;
    const outside = () => new FileRequestError('That leads outside this volume.', 422);
    const full = (path: string) => {
        if (path.split('/').includes('..')) throw outside();
        return path === '/' ? base : `${base}${path}`;
    };
    const relative = (path: string) => {
        for (const folder of [real, base]) {
            if (path === folder) return '/';
            if (path.startsWith(`${folder}/`)) return path.slice(folder.length);
        }
        throw outside();
    };
    /** A link pointing out of the folder is listed but cannot be opened. */
    const contain =
        (directory: string) =>
        (entry: FileEntry): FileEntry => {
            if (entry.type !== 'symlink' || entry.link_target === null) return entry;
            const target = entry.link_target;
            try {
                relative(normalize(target.startsWith('/') ? target : `${directory}/${target}`));
                return entry;
            } catch {
                return { ...entry, usable: false };
            }
        };
    const run = async <T>(request: () => Promise<T>): Promise<T> => {
        try {
            return await request();
        } catch (failure) {
            if (!(failure instanceof FileRequestError)) throw failure;
            const message = failure.message.replaceAll(`${real}/`, '/').replaceAll(`${base}/`, '/');
            throw new FileRequestError(message.replaceAll(real, '/').replaceAll(base, '/'), failure.status);
        }
    };

    return {
        streamed: api.streamed,
        previewUrl: (path) => api.previewUrl(full(path)),
        list: (path) =>
            run(async (): Promise<DirectoryListing> => {
                const listing = await api.list(full(path));
                if (path === '/') real = listing.path;
                return {
                    ...listing,
                    path: relative(listing.path),
                    entries: listing.entries.map(contain(listing.path)),
                };
            }),
        read: (path) =>
            run(async () => {
                const file = await api.read(full(path));
                return { ...file, path: relative(file.path) };
            }),
        save: (path, text, sha256) => run(() => api.save(full(path), text, sha256)),
        createFile: (directory, name) => run(() => api.createFile(full(directory), name)),
        createFolder: (directory, name) => run(() => api.createFolder(full(directory), name)),
        rename: (path, name) => run(() => api.rename(full(path), name)),
        remove: (path) => run(() => api.remove(full(path))),
        upload: (directory, file) => run(() => api.upload(full(directory), file)),
        download: (path) => run(() => api.download(full(path))),
    };
}
