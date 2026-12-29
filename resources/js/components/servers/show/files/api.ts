import { csrfToken } from '../../../../lib/csrfToken';
import { errorMessage } from '../../../../lib/errorMessage';

export type EntryType = 'file' | 'directory' | 'symlink' | 'other';
export type PathWarning = 'kernel' | 'secrets' | 'system' | 'panel_data' | 'docker_data';

export interface FileEntry {
    name: string;
    usable: boolean;
    type: EntryType;
    target_type: EntryType | null;
    link_target: string | null;
    size: number;
    mode: string;
    owner: string;
    group: string;
    /** Seconds since the Unix epoch. */
    modified: number;
    warning: PathWarning | null;
    removable: boolean;
}

export interface DirectoryListing {
    path: string;
    warning: PathWarning | null;
    writable: boolean;
    truncated: boolean;
    entries: FileEntry[];
}

export interface FileContents {
    path: string;
    size: number;
    mode: string;
    modified: number;
    warning: PathWarning | null;
    binary: boolean;
    truncated: boolean;
    text: string | null;
    sha256: string | null;
}

export const MAX_UPLOAD_BYTES = 25 * 1024 * 1024;

export class FileRequestError extends Error {
    constructor(
        message: string,
        readonly status: number,
    ) {
        super(message);
    }
}

export async function send(url: string, method = 'GET', body?: FormData | object): Promise<Response> {
    const json = body !== undefined && !(body instanceof FormData);
    let response: Response;
    try {
        response = await fetch(url, {
            method,
            headers: {
                Accept: 'application/json',
                'X-XSRF-TOKEN': csrfToken(),
                ...(json ? { 'Content-Type': 'application/json' } : {}),
            },
            body: json ? JSON.stringify(body) : (body as FormData | undefined),
        });
    } catch {
        throw new FileRequestError('The panel could not be reached.', 0);
    }
    if (!response.ok) {
        const message = errorMessage(await response.text()) ?? `The request failed (${response.status}).`;
        throw new FileRequestError(message, response.status);
    }
    return response;
}

/** Where the files are: it only changes what the manager calls the place. */
export type FilesPlace = 'server' | 'container' | 'bucket';

/** `selector` is sent with every request, to say which container of a service is meant. */
export function filesApi(base: string, selector: Record<string, string> = {}) {
    const url = (suffix = '', path?: string) => {
        const params = new URLSearchParams(selector);
        if (path !== undefined) params.set('file_path', path);
        const query = params.toString();
        return `${base}${suffix}${query ? `?${query}` : ''}`;
    };
    const get = async <T>(url: string) => (await send(url)).json() as Promise<T>;

    return {
        /** Where the browser can show the file itself, for the types `previewKind` knows. */
        previewUrl: (path: string) => `${url('/download', path)}&inline=1`,
        /** Whether the file is streamed from storage rather than read whole from a host. */
        streamed: false,
        list: (path: string) => get<DirectoryListing>(url('', path)),
        read: (path: string) => get<FileContents>(url('/content', path)),
        save: async (path: string, text: string, sha256: string) => {
            const response = await send(url('/content'), 'PUT', {
                file_path: path,
                file_text: text,
                expected_sha256: sha256,
            });
            return (await response.json()) as { sha256: string };
        },
        createFile: (directory: string, name: string) =>
            send(url(), 'POST', { directory_path: directory, file_name: name }),
        createFolder: (directory: string, name: string) =>
            send(url('/directories'), 'POST', { directory_path: directory, file_name: name }),
        rename: (path: string, name: string) => send(url('/renames'), 'POST', { file_path: path, new_name: name }),
        remove: (path: string) => send(url('', path), 'DELETE'),
        upload: (directory: string, file: File) => {
            const body = new FormData();
            body.append('directory_path', directory);
            body.append('upload', file);
            return send(url('/uploads'), 'POST', body);
        },
        download: async (path: string) => {
            const blob = await (await send(url('/download', path))).blob();
            const link = document.createElement('a');
            link.href = URL.createObjectURL(blob);
            link.download = baseName(path);
            link.click();
            setTimeout(() => URL.revokeObjectURL(link.href), 1000);
        },
    };
}

export type FilesApi = ReturnType<typeof filesApi>;

/** A destination's bucket. Backups can be huge, so the browser streams a download instead of buffering it. */
export function bucketFilesApi(destinationId: number): FilesApi {
    const base = `/destinations/${destinationId}/files`;
    return {
        ...filesApi(base),
        streamed: true,
        download: async (path: string) => {
            const link = document.createElement('a');
            link.href = `${base}/download?${new URLSearchParams({ file_path: path })}`;
            link.download = baseName(path);
            link.click();
        },
    };
}

export const joinPath = (directory: string, name: string) => `${directory.replace(/\/$/, '')}/${name}`;
export const parentPath = (path: string) => path.slice(0, path.lastIndexOf('/')) || '/';
export const baseName = (path: string) => path.slice(path.lastIndexOf('/') + 1) || '/';

export const isFolder = (entry: Pick<FileEntry, 'type' | 'target_type'>) =>
    entry.type === 'directory' || (entry.type === 'symlink' && entry.target_type === 'directory');

export const isOpenable = (entry: FileEntry) =>
    entry.usable && (isFolder(entry) || entry.type === 'file' || entry.target_type === 'file');
