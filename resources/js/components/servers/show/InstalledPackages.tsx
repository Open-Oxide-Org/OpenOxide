import { useHttp } from '@inertiajs/react';
import { Loader2, Lock, Package, ServerOff, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { useStaleFollowUp } from '../../../hooks/useStaleFollowUp';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { ConfirmDialog } from '../../ListKit';
import { DataTable, RowAction, TableEmpty, Td, Th, Tr } from '../../ui/table';
import type { Inspected } from '../ServerSections';
import { familyOf, PackageIcon } from './packageFamily';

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
}: {
    serverId: number;
    result: Inspected<InstalledList> | null;
    canChange: boolean;
    busy: boolean;
    onRemove: (name: string) => void;
}) {
    const preview = useHttp<Record<string, never>, Inspected<Removal>>({});
    const [removal, setRemoval] = useState<Removal | null>(null);
    const [previewing, setPreviewing] = useState<string | null>(null);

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

    return (
        <>
            <DataTable
                storageKey="server-show-installed"
                className="min-h-64"
                minWidth={0}
                footer={
                    total > packages.length && (
                        <p className="shrink-0 border-t border-border/70 px-5 py-2.5 text-xs text-muted-foreground tabular-nums">
                            Showing {packages.length} of {total.toLocaleString()}. Search to narrow the list.
                        </p>
                    )
                }
                head={
                    <>
                        <Th first icon={<Package className="size-3.5" />}>
                            Package
                        </Th>
                        <Th width={260} className="max-sm:hidden">
                            Version
                        </Th>
                        <Th width={110} className="max-md:hidden">
                            Arch
                        </Th>
                        <Th width={64}>Actions</Th>
                    </>
                }
            >
                {packages.map((pkg) => (
                    <Tr key={`${pkg.name}:${pkg.arch}:${pkg.version}`}>
                        <Td first height={44}>
                            <PackageIcon family={familyOf(pkg.name)} />
                            <span className="min-w-0">
                                <span className="block truncate font-mono text-xs" title={pkg.name}>
                                    {pkg.name}
                                </span>
                                {/* Narrow screens have no room for a version column. */}
                                <span className="block truncate font-mono text-[11px] text-muted-foreground sm:hidden">
                                    {pkg.version}
                                </span>
                            </span>
                        </Td>
                        <Td mono muted height={44} className="max-sm:hidden">
                            <span className="truncate" title={pkg.version}>
                                {pkg.version}
                            </span>
                        </Td>
                        <Td mono muted height={44} className="max-md:hidden">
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
        </>
    );
}
