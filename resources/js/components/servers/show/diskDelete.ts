import { joinPath, parentPath } from './files/api';

/** What the server refuses to delete beyond the children of `/`; mirrors `file_policy.rs`. */
const CRITICAL = new Set([
    '/boot/efi',
    '/etc/fstab',
    '/etc/group',
    '/etc/openoxide',
    '/etc/passwd',
    '/etc/shadow',
    '/etc/ssh',
    '/etc/sudoers',
    '/etc/systemd',
    '/opt/openoxide',
    '/usr/bin',
    '/usr/lib',
    '/usr/lib64',
    '/usr/local',
    '/usr/sbin',
    '/usr/share',
    '/var/lib',
    '/var/lib/docker',
    '/var/lib/docker/volumes',
    '/var/lib/openoxide',
    '/var/log',
]);

const within = (path: string, folder: string) => path === folder || path.startsWith(`${folder.replace(/\/$/, '')}/`);

/** Why `path` must not be deleted from a scan, or `null` when it may be. */
export function deleteBlock(path: string, mounts: { path: string }[]): string | null {
    if (['/proc', '/sys', '/dev'].some((folder) => within(path, folder))) return 'Kernel files are read only';
    if (parentPath(path) === '/' || CRITICAL.has(path)) return 'Critical system path';
    // Deleting a folder above a mount empties everything around it that is on the same disk.
    if (mounts.some((mount) => within(mount.path, path))) return 'Holds a mounted filesystem';
    return null;
}

interface Scan {
    path: string;
    total: number | null;
    entries: { name: string; size: number }[];
}

/** Scans as they stand once `path`, of `size` bytes, is gone: nothing is walked again. */
export function withoutDeleted<T extends Scan>(
    scans: Record<string, T | undefined>,
    path: string,
    size: number,
): Record<string, T | undefined> {
    const less = (bytes: number) => Math.max(bytes - size, 0);
    return Object.fromEntries(
        Object.entries(scans).flatMap(([key, scan]) => {
            if (!scan || within(scan.path, path)) return [];
            if (!within(path, scan.path)) return [[key, scan]];
            const entries = scan.entries.flatMap((entry) => {
                const at = joinPath(scan.path, entry.name);
                if (at === path) return [];
                return [within(path, at) ? { ...entry, size: less(entry.size) } : entry];
            });
            return [[key, { ...scan, total: scan.total === null ? null : less(scan.total), entries }]];
        }),
    );
}
