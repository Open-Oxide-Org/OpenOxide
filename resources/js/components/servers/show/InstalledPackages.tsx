import { useHttp } from '@inertiajs/react';
import { Loader2, Lock, Package, ServerOff, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useStaleFollowUp } from '../../../hooks/useStaleFollowUp';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { ConfirmDialog } from '../../ListKit';
import { DataTable, RowAction, TableEmpty, Td, Th, Tr } from '../../ui/table';
import type { Inspected } from '../ServerSections';
import { BulkAction, BulkBar, useSelection } from './docker/bulk';
import { familyOf, PackageIcon } from './packageFamily';
import { isActive, type usePackageRuns } from './PackageRunSheet';

interface InstalledPackage {
    name: string;
    version: string;
    arch: string;
    protected: boolean;
}

interface InstalledList {
    packages: InstalledPackage[];
    total: number;
}

interface Removal {
    name: string;
    removes: string[];
    refusal: string | null;
}

const SEARCH_DELAY_MS = 300;
/** Each removal is previewed and run on its own, so a batch stays short. */
const MAX_BULK = 20;
/** A finished run frees the server a moment after it says it is done. */
const BUSY_RETRIES = 5;
const BUSY_RETRY_MS = 1500;

async function previewRemoval(serverId: number, name: string): Promise<Removal> {
    const response = await fetch(`/servers/${serverId}/packages/${encodeURIComponent(name)}/removal`, {
        headers: { Accept: 'application/json' },
    });
    const body = await response.text();
    if (!response.ok) throw new Error(errorMessage(body) ?? 'The removal could not be checked.');
    const inspected = JSON.parse(body) as Inspected<Removal>;
    if (inspected.state === 'unavailable') throw new Error(inspected.reason);
    if (inspected.report.refusal) throw new Error(inspected.report.refusal);
    return inspected.report;
}

/**
 * Removes previewed packages one run at a time, each guarded like a single removal. The queue lives in
 * the page, so leaving it stops after the run in progress.
 */
export function useRemovalQueue(runs: ReturnType<typeof usePackageRuns>) {
    const [queue, setQueue] = useState<{ waiting: Removal[]; current: Removal; done: number; total: number } | null>(
        null,
    );
    const runId = useRef<number | null>(null);
    const timer = useRef<number | undefined>(undefined);

    useEffect(() => () => window.clearTimeout(timer.current), []);

    const remove = (name: string, attempt = 0) => {
        runs.start('remove', [name], {
            quiet: true,
            onStarted: (run) => (runId.current = run.id),
            onRefused: (message) => {
                if (attempt < BUSY_RETRIES) {
                    timer.current = window.setTimeout(() => remove(name, attempt + 1), BUSY_RETRY_MS);
                    return;
                }
                setQueue(null);
                toast.error(`Stopped at ${name}: ${message}`);
            },
        });
    };

    const start = (removals: Removal[]) => {
        const [current, ...waiting] = removals;
        if (!current) return;
        setQueue({ waiting, current, done: 0, total: removals.length });
        remove(current.name);
    };

    const { run } = runs;
    useEffect(() => {
        if (!queue || !run || runId.current === null) return;
        // Opening another run's log stops the following of this one.
        if (run.id !== runId.current) {
            setQueue(null);
            toast.error(`Stopped after ${queue.current.name}; ${queue.waiting.length} left untouched.`);
            return;
        }
        if (isActive(run)) return;
        runId.current = null;
        if (run.status === 'failed') {
            setQueue(null);
            toast.error(`Removing ${queue.current.name} failed; ${queue.waiting.length} left untouched.`);
            runs.setOpen(true);
            return;
        }
        // What went as a dependency needs no run of its own.
        const [next, ...waiting] = queue.waiting.filter(({ name }) => !queue.current.removes.includes(name));
        if (!next) {
            setQueue(null);
            toast.success(`${queue.total} packages removed`);
            return;
        }
        setQueue({ waiting, current: next, done: queue.total - waiting.length - 1, total: queue.total });
        remove(next.name);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [run]);

    return { start, running: queue !== null, progress: queue };
}

/** The host's installed packages, narrowed on the host because it sends only the first few hundred. */
export function useInstalledPackages(serverId: number, query: string) {
    const list = useHttp<Record<string, never>, Inspected<InstalledList>>({});
    const [result, setResult] = useState<Inspected<InstalledList> | null>(null);
    const [count, setCount] = useState<number>();
    const [loading, setLoading] = useState(true);
    const [revision, setRevision] = useState(0);
    const forced = useRef(false);
    const search = query.trim();

    useEffect(() => {
        let stale = false;
        const settle = (next: Inspected<InstalledList>) => {
            if (stale) return;
            setResult(next);
            setLoading(false);
            if (next.state === 'ready' && search === '') setCount(next.report.total);
        };
        const unavailable = () => settle({ state: 'unavailable', reason: 'The panel could not reach this server.' });
        const timer = window.setTimeout(() => {
            setLoading(true);
            const refresh = forced.current ? '&refresh=1' : '';
            forced.current = false;
            void list
                .get(`/servers/${serverId}/packages?query=${encodeURIComponent(search)}${refresh}`, {
                    onSuccess: settle,
                    onHttpException: unavailable,
                    onNetworkError: unavailable,
                })
                .catch(() => undefined);
        }, SEARCH_DELAY_MS);
        return () => {
            stale = true;
            window.clearTimeout(timer);
        };
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [serverId, search, revision]);

    const again = () => setRevision((current) => current + 1);
    useStaleFollowUp(result, loading, again);

    const reload = () => {
        forced.current = true;
        again();
    };

    return { result, count, loading, reload };
}

export function InstalledPackages({
    serverId,
    result,
    canChange,
    busy,
    onRemove,
    queue,
}: {
    serverId: number;
    result: Inspected<InstalledList> | null;
    canChange: boolean;
    busy: boolean;
    onRemove: (name: string) => void;
    queue: ReturnType<typeof useRemovalQueue>;
}) {
    const preview = useHttp<Record<string, never>, Inspected<Removal>>({});
    const [removal, setRemoval] = useState<Removal | null>(null);
    const [previewing, setPreviewing] = useState<string | null>(null);
    const [checking, setChecking] = useState(false);
    const [batch, setBatch] = useState<{ removals: Removal[]; skipped: string[] } | null>(null);
    const listed = result?.state === 'ready' ? result.report.packages : [];
    const removable = listed.filter((pkg) => !pkg.protected);
    const selection = useSelection(removable, removable, (pkg) => pkg.name, { height: 44 });
    const picked = [...new Set(selection.picked.map((pkg) => pkg.name))];

    const askRemovePicked = async () => {
        setChecking(true);
        const removals: Removal[] = [];
        const skipped: string[] = [];
        for (const name of picked) {
            try {
                removals.push(await previewRemoval(serverId, name));
            } catch (failure) {
                skipped.push(`${name}: ${(failure as Error).message}`);
            }
        }
        setChecking(false);
        if (removals.length === 0) toast.error(skipped[0]);
        else setBatch({ removals, skipped });
    };

    const askRemove = (name: string) => {
        setPreviewing(name);
        const failed = (message: string) => {
            setPreviewing(null);
            toast.error(message);
        };
        void preview
            .get(`/servers/${serverId}/packages/${encodeURIComponent(name)}/removal`, {
                onSuccess: (response) => {
                    if (response.state === 'unavailable') return failed(response.reason);
                    if (response.report.refusal) return failed(response.report.refusal);
                    setPreviewing(null);
                    setRemoval(response.report);
                },
                onHttpException: (response: { data: unknown }) => {
                    failed(errorMessage(response.data) ?? 'The removal could not be checked.');
                },
                onNetworkError: () => failed('The panel did not answer.'),
            })
            .catch(() => undefined);
    };

    if (result === null) {
        return (
            <TableEmpty
                icon={<Loader2 className="size-8 animate-spin" strokeWidth={1.5} />}
                title="Listing packages…"
            />
        );
    }
    if (result.state === 'unavailable') {
        return (
            <TableEmpty
                icon={<ServerOff className="size-8" strokeWidth={1.5} />}
                title="Packages could not be listed"
                hint={result.reason}
            />
        );
    }

    const { packages, total } = result.report;
    const dependents = removal?.removes.filter((name) => name !== removal.name) ?? [];
    if (packages.length === 0) return <TableEmpty title="No packages match" hint="Try a different search." />;
    const batchNames = batch?.removals.map(({ name }) => name) ?? [];
    const extra = [...new Set(batch?.removals.flatMap(({ removes }) => removes) ?? [])].filter(
        (name) => !batchNames.includes(name),
    );

    return (
        <>
            <DataTable
                storageKey={`server-show-installed-split${canChange ? '-select' : ''}`}
                minWidth={0}
                footer={
                    <>
                        {queue.progress && (
                            <p
                                role="status"
                                className="flex shrink-0 items-center gap-2 border-t border-border/70 px-5 py-2.5 text-xs text-muted-foreground tabular-nums"
                            >
                                <Loader2 aria-hidden className="size-3.5 animate-spin" />
                                <span className="truncate">
                                    Removing {queue.progress.done + 1} of {queue.progress.total}:{' '}
                                    {queue.progress.current.name}. Keep this page open.
                                </span>
                            </p>
                        )}
                        <BulkBar count={picked.length} running={checking} onClear={selection.clear}>
                            {picked.length > MAX_BULK && (
                                <span className="text-muted-foreground">{MAX_BULK} at most</span>
                            )}
                            <BulkAction
                                danger
                                label="Remove"
                                icon={<Trash2 />}
                                eligible={picked.length > MAX_BULK ? 0 : picked.length}
                                running={checking || busy}
                                onClick={() => void askRemovePicked()}
                            />
                        </BulkBar>
                        {total > packages.length && (
                            <p className="shrink-0 border-t border-border/70 px-5 py-2.5 text-xs text-muted-foreground tabular-nums">
                                Showing {packages.length} of {total.toLocaleString()}. Search to narrow the list.
                            </p>
                        )}
                    </>
                }
                head={
                    <>
                        {canChange && selection.head}
                        <Th first={!canChange} icon={<Package className="size-3.5" />}>
                            Package
                        </Th>
                        <Th width={190} className="@max-md:hidden">
                            Version
                        </Th>
                        <Th width={90} className="@max-2xl:hidden">
                            Arch
                        </Th>
                        <Th width={64}>Actions</Th>
                    </>
                }
            >
                {packages.map((pkg) => (
                    <Tr key={`${pkg.name}:${pkg.arch}:${pkg.version}`}>
                        {canChange && (pkg.protected ? <Td first height={44} /> : selection.cell(pkg, pkg.name))}
                        <Td first={!canChange} height={44}>
                            <PackageIcon family={familyOf(pkg.name)} />
                            <span className="min-w-0">
                                <span className="block truncate font-mono text-xs" title={pkg.name}>
                                    {pkg.name}
                                </span>
                                {/* Narrow screens have no room for a version column. */}
                                <span className="block truncate font-mono text-[11px] text-muted-foreground @md:hidden">
                                    {pkg.version}
                                </span>
                            </span>
                        </Td>
                        <Td mono muted height={44} className="@max-md:hidden">
                            <span className="truncate" title={pkg.version}>
                                {pkg.version}
                            </span>
                        </Td>
                        <Td mono muted height={44} className="@max-2xl:hidden">
                            {pkg.arch}
                        </Td>
                        <Td height={44}>
                            {pkg.protected ? (
                                <span
                                    title="Protected: the panel does not remove it"
                                    className="flex size-7 shrink-0 items-center justify-center"
                                >
                                    <Lock aria-label="Protected" className="size-3.5 text-muted-foreground/60" />
                                </span>
                            ) : canChange ? (
                                <RowAction
                                    danger
                                    label={`Remove ${pkg.name}`}
                                    disabled={busy || previewing !== null}
                                    onClick={() => askRemove(pkg.name)}
                                >
                                    {previewing === pkg.name ? (
                                        <Loader2 className="size-3.5 animate-spin" />
                                    ) : (
                                        <Trash2 className="size-3.5" />
                                    )}
                                </RowAction>
                            ) : null}
                        </Td>
                    </Tr>
                ))}
            </DataTable>
            <ConfirmDialog
                open={removal !== null}
                onClose={() => setRemoval(null)}
                onConfirm={() => {
                    if (removal) onRemove(removal.name);
                    setRemoval(null);
                }}
                title={`Remove ${removal?.name ?? ''}?`}
                description={
                    dependents.length === 0
                        ? 'Nothing else depends on it. Configuration files are kept.'
                        : 'Packages that depend on it are removed too. Configuration files are kept.'
                }
                confirmLabel="Remove"
            >
                {dependents.length > 0 && (
                    <div className="mt-3 overflow-hidden rounded-md border border-border text-xs">
                        <p className="border-b border-border bg-muted/40 px-3 py-2 font-medium text-foreground tabular-nums">
                            Also removed: {dependents.length}
                        </p>
                        <ul className="max-h-40 overflow-y-auto px-3 py-2 font-mono text-muted-foreground">
                            {dependents.map((name) => (
                                <li key={name} className="truncate" title={name}>
                                    {name}
                                </li>
                            ))}
                        </ul>
                    </div>
                )}
            </ConfirmDialog>
            <ConfirmDialog
                open={batch !== null}
                onClose={() => setBatch(null)}
                onConfirm={() => {
                    if (batch) queue.start(batch.removals);
                    selection.clear();
                    setBatch(null);
                }}
                title={`Remove ${batchNames.length} ${batchNames.length === 1 ? 'package' : 'packages'}?`}
                description="They are removed one at a time, so keep this page open. Configuration files are kept."
                confirmLabel="Remove"
            >
                {[
                    { title: 'Selected', names: batchNames },
                    { title: 'Also removed', names: extra },
                    { title: 'Skipped', names: batch?.skipped ?? [] },
                ].map(
                    ({ title, names }) =>
                        names.length > 0 && (
                            <div key={title} className="mt-3 overflow-hidden rounded-md border border-border text-xs">
                                <p className="border-b border-border bg-muted/40 px-3 py-2 font-medium text-foreground tabular-nums">
                                    {title}: {names.length}
                                </p>
                                <ul className="max-h-32 overflow-y-auto px-3 py-2 font-mono text-muted-foreground">
                                    {names.map((name) => (
                                        <li key={name} className="truncate" title={name}>
                                            {name}
                                        </li>
                                    ))}
                                </ul>
                            </div>
                        ),
                )}
            </ConfirmDialog>
        </>
    );
}
