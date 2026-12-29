import { ChevronRight, File, Folder, FolderOpen, HardDrive, Link2, RefreshCw, Square } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { cn } from '../../../lib/utils';
import { ActionButton } from '../../services/studio/RowActions';
import { formatBytes } from '../../shared/serviceStats';
import { Button } from '../../ui/button';
import { TableEmpty } from '../../ui/table';
import { FileRequestError, joinPath, parentPath, send } from './files/api';
import { CARD } from './SectionHeader';

interface Mount {
    path: string;
    device: string;
    filesystem: string;
    size: number;
    used: number;
    available: number;
    inodes: { total: number; used: number } | null;
}

interface UsageEntry {
    name: string;
    kind: 'directory' | 'file' | 'symlink';
    size: number;
}

interface FolderUsage {
    path: string;
    total: number | null;
    entries: UsageEntry[];
    truncated: boolean;
}

/** Percent used as `df` counts it: of what an unprivileged process could ever fill. */
const percent = (used: number, available: number) =>
    used + available > 0 ? Math.ceil((used / (used + available)) * 100) : 0;

const fill = (value: number) => (value >= 90 ? 'bg-red-500' : value >= 75 ? 'bg-amber-500' : 'bg-primary/70');

function Meter({ label, value, className }: { label: string; value: number; className?: string }) {
    return (
        <div
            role="meter"
            aria-label={label}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(value)}
            className={cn('h-1.5 overflow-hidden rounded-full bg-muted', className)}
        >
            <div className={cn('h-full rounded-full', fill(value))} style={{ width: `${Math.min(value, 100)}%` }} />
        </div>
    );
}

function Mounts({ mounts, onScan }: { mounts: Mount[]; onScan: (path: string) => void }) {
    return (
        <div className={cn(CARD, 'shrink-0 overflow-x-auto')}>
            <table className="w-full text-xs whitespace-nowrap tabular-nums">
                <thead className="text-left text-muted-foreground">
                    <tr>
                        {['Mount', 'Type', 'Space', 'Used', 'Size', 'Free', 'Inodes', 'Inodes used'].map((heading) => (
                            <th key={heading} className="px-3 py-2 font-medium">
                                {heading}
                            </th>
                        ))}
                    </tr>
                </thead>
                <tbody>
                    {mounts.map((mount) => {
                        const space = percent(mount.used, mount.available);
                        const inodes = mount.inodes ? (mount.inodes.used / mount.inodes.total) * 100 : null;
                        return (
                            <tr key={mount.path} className="border-t border-border/60">
                                <td className="max-w-64 px-3 py-2">
                                    <button
                                        type="button"
                                        title={`Scan ${mount.path} (${mount.device})`}
                                        className="block max-w-full cursor-pointer truncate font-mono hover:underline"
                                        onClick={() => onScan(mount.path)}
                                    >
                                        {mount.path}
                                    </button>
                                </td>
                                <td className="px-3 py-2 text-muted-foreground">{mount.filesystem}</td>
                                <td className="px-3 py-2">
                                    <div className="flex items-center gap-2">
                                        <Meter label={`Space used on ${mount.path}`} value={space} className="w-24" />
                                        <span>{space}%</span>
                                    </div>
                                </td>
                                <td className="px-3 py-2">{formatBytes(mount.used)}</td>
                                <td className="px-3 py-2">{formatBytes(mount.size)}</td>
                                <td className="px-3 py-2">{formatBytes(mount.available)}</td>
                                <td className="px-3 py-2">
                                    {inodes === null ? (
                                        <span className="text-muted-foreground">—</span>
                                    ) : (
                                        <div className="flex items-center gap-2">
                                            <Meter
                                                label={`Inodes used on ${mount.path}`}
                                                value={inodes}
                                                className="w-16"
                                            />
                                            <span>{Math.ceil(inodes)}%</span>
                                        </div>
                                    )}
                                </td>
                                <td className="px-3 py-2 text-muted-foreground">
                                    {mount.inodes
                                        ? `${mount.inodes.used.toLocaleString()} / ${mount.inodes.total.toLocaleString()}`
                                        : '—'}
                                </td>
                            </tr>
                        );
                    })}
                </tbody>
            </table>
        </div>
    );
}

const ICONS = { directory: Folder, file: File, symlink: Link2 };

/** Mounts and one folder at a time of what fills them. The host is asked only on a click. */
export function DiskUsage({ serverId, onBrowse }: { serverId: number; onBrowse: (folder: string) => void }) {
    const base = `/servers/${serverId}`;
    const [mounts, setMounts] = useState<Mount[] | null>(null);
    const [mountsError, setMountsError] = useState<string | null>(null);
    const [loadingMounts, setLoadingMounts] = useState(false);
    const [path, setPath] = useState<string | null>(null);
    const [folders, setFolders] = useState<Record<string, FolderUsage | undefined>>({});
    const [scanning, setScanning] = useState<string | null>(null);
    const [error, setError] = useState<string | null>(null);
    const busy = useRef(false);

    const loadMounts = useCallback(async () => {
        setLoadingMounts(true);
        try {
            setMounts(await (await send(`${base}/disk-mounts`)).json());
            setMountsError(null);
        } catch (failure) {
            setMountsError((failure as Error).message);
        } finally {
            setLoadingMounts(false);
        }
    }, [base]);

    useEffect(() => {
        void loadMounts();
    }, [loadMounts]);

    const scan = async (folder: string) => {
        if (busy.current) return;
        busy.current = true;
        setPath(folder);
        setScanning(folder);
        setError(null);
        try {
            const response = await send(`${base}/disk-usage?${new URLSearchParams({ file_path: folder })}`);
            const usage: FolderUsage = await response.json();
            setFolders((all) => ({ ...all, [folder]: usage }));
        } catch (failure) {
            setError((failure as FileRequestError).message);
        } finally {
            busy.current = false;
            setScanning(null);
        }
    };

    /** A folder already scanned is shown as it was; only Refresh walks it again. */
    const open = (folder: string) => {
        if (busy.current) return;
        if (!folders[folder]) return void scan(folder);
        setPath(folder);
        setError(null);
    };

    const stop = () => void send(`${base}/disk-usage`, 'DELETE').catch((failure: Error) => setError(failure.message));

    const usage = path === null ? undefined : folders[path];
    const largest = usage?.entries[0]?.size ?? 0;
    const parts = path?.split('/').filter(Boolean) ?? [];
    const crumbs = ['/', ...parts.map((_, index) => `/${parts.slice(0, index + 1).join('/')}`)];

    return (
        <div data-testid="disk-usage" className="flex min-h-0 flex-1 flex-col gap-3">
            {mounts && mounts.length > 0 && <Mounts mounts={mounts} onScan={open} />}
            {mountsError && <p className="text-xs text-destructive">{mountsError}</p>}

            <div className="flex min-h-[320px] flex-1 flex-col overflow-hidden rounded-xl border border-border/60 bg-card">
                <div className="flex h-10 shrink-0 items-center gap-1 border-b border-border/60 bg-muted/30 px-1.5">
                    <nav
                        aria-label="Scanned folder"
                        className="flex min-w-0 flex-1 items-center overflow-x-auto px-1.5"
                    >
                        {path === null ? (
                            <span className="text-xs text-muted-foreground">No folder scanned</span>
                        ) : (
                            crumbs.map((crumb, index) => (
                                <span key={crumb} className="flex shrink-0 items-center">
                                    {index > 0 && <ChevronRight className="size-3 text-muted-foreground" />}
                                    <button
                                        type="button"
                                        className="cursor-pointer rounded px-1 font-mono text-xs hover:underline"
                                        onClick={() => open(crumb)}
                                    >
                                        {index === 0 ? '/' : parts[index - 1]}
                                    </button>
                                </span>
                            ))
                        )}
                    </nav>
                    {usage?.total != null && (
                        <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                            {formatBytes(usage.total)}
                        </span>
                    )}
                    {path !== null && (
                        <ActionButton label="Open in Files" onClick={() => onBrowse(usage?.path ?? path)}>
                            <FolderOpen />
                        </ActionButton>
                    )}
                    {scanning !== null ? (
                        <ActionButton label="Cancel scan" onClick={stop}>
                            <Square />
                        </ActionButton>
                    ) : (
                        <ActionButton
                            label={path === null ? 'Refresh mounts' : 'Scan again'}
                            disabled={loadingMounts}
                            onClick={() => {
                                void loadMounts();
                                if (path !== null) void scan(path);
                            }}
                        >
                            <RefreshCw className={cn(loadingMounts && 'animate-spin')} />
                        </ActionButton>
                    )}
                </div>

                <div className="min-h-0 flex-1 overflow-auto" aria-busy={scanning !== null}>
                    {scanning !== null ? (
                        <TableEmpty
                            className="border-0! bg-transparent!"
                            icon={<RefreshCw className="size-6 animate-spin" strokeWidth={1.5} />}
                            title={`Scanning ${scanning}…`}
                            hint="It runs at low priority and stops after 45 seconds."
                        />
                    ) : error ? (
                        <TableEmpty className="border-0! bg-transparent!" title="Scan did not finish" hint={error} />
                    ) : !usage ? (
                        <TableEmpty
                            className="border-0! bg-transparent!"
                            icon={<HardDrive className="size-8" strokeWidth={1.5} />}
                            title="See what fills the disk"
                            hint="A scan reads a lot from the disk, so it starts only when you ask."
                            action={
                                <Button type="button" variant="outline" size="sm" onClick={() => open('/')}>
                                    Scan /
                                </Button>
                            }
                        />
                    ) : (
                        <>
                            {(usage.total === null || usage.truncated) && (
                                <p className="border-b border-border/60 px-3 py-1.5 text-xs text-amber-600 dark:text-amber-400">
                                    {usage.total === null
                                        ? 'Partial result: the time limit was reached, so some folders are missing.'
                                        : `Only the ${usage.entries.length} largest entries are listed.`}
                                </p>
                            )}
                            {(usage.path === '/var/lib/docker' || usage.path.startsWith('/var/lib/docker/')) && (
                                <p className="border-b border-border/60 px-3 py-1.5 text-xs text-muted-foreground">
                                    Docker owns these files. Free space with{' '}
                                    <a href="#cleanup" className="underline">
                                        Docker cleanup
                                    </a>
                                    , not by deleting them.
                                </p>
                            )}
                            {usage.entries.length === 0 && usage.total !== null && (
                                <TableEmpty className="border-0! bg-transparent!" title="This folder is empty" />
                            )}
                            <ul>
                                {usage.entries.map((entry) => {
                                    const Icon = ICONS[entry.kind];
                                    const share = largest > 0 ? (entry.size / largest) * 100 : 0;
                                    const folder = entry.kind === 'directory';
                                    return (
                                        <li key={entry.name} className="border-b border-border/40">
                                            <button
                                                type="button"
                                                title={folder ? `Open ${entry.name}` : `Show ${entry.name} in Files`}
                                                onClick={() =>
                                                    folder
                                                        ? open(joinPath(usage.path, entry.name))
                                                        : onBrowse(usage.path)
                                                }
                                                className="grid w-full cursor-pointer grid-cols-[1rem_minmax(0,2fr)_minmax(0,3fr)_5rem] items-center gap-3 px-3 py-1.5 text-left text-xs hover:bg-muted/40"
                                            >
                                                <Icon className="size-4 text-muted-foreground" />
                                                <span className="truncate">{entry.name}</span>
                                                <span
                                                    aria-hidden
                                                    className="h-1.5 overflow-hidden rounded-full bg-muted"
                                                >
                                                    <span
                                                        className="block h-full rounded-full bg-primary/60"
                                                        style={{ width: `${share}%` }}
                                                    />
                                                </span>
                                                <span className="text-right tabular-nums">
                                                    {formatBytes(entry.size)}
                                                </span>
                                            </button>
                                        </li>
                                    );
                                })}
                            </ul>
                            {usage.path !== '/' && (
                                <button
                                    type="button"
                                    className="cursor-pointer px-3 py-2 text-xs text-muted-foreground hover:underline"
                                    onClick={() => open(parentPath(usage.path))}
                                >
                                    Up one folder
                                </button>
                            )}
                        </>
                    )}
                </div>
            </div>
        </div>
    );
}
