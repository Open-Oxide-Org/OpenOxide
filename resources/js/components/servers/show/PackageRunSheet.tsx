import { useHttp } from '@inertiajs/react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useEventSource } from '../../../hooks/useEventSource';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { LogViewer } from '../../services/LogViewer';
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
import { type DotTone, DotLabel } from '../swarmShared';

export type PackageOperation =
    | 'refresh'
    | 'upgrade_selected'
    | 'upgrade_security'
    | 'upgrade_all'
    | 'install'
    | 'remove';

export interface PackageRun {
    id: number;
    operation: PackageOperation;
    packages: string[];
    status: 'queued' | 'running' | 'succeeded' | 'failed';
    message: string | null;
}

export const OPERATION_LABEL: Record<PackageOperation, string> = {
    refresh: 'Refresh package index',
    upgrade_selected: 'Upgrade selected packages',
    upgrade_security: 'Upgrade security updates',
    upgrade_all: 'Upgrade all packages',
    install: 'Install package',
    remove: 'Remove package',
};

const RUN_STATUS: Record<PackageRun['status'], { label: string; tone: DotTone }> = {
    queued: { label: 'Queued', tone: 'muted' },
    running: { label: 'Running', tone: 'info' },
    succeeded: { label: 'Finished', tone: 'success' },
    failed: { label: 'Failed', tone: 'danger' },
};

const RECONNECT_MS = 2000;

export const isActive = (run: PackageRun | null) => run?.status === 'queued' || run?.status === 'running';

/** The server's newest package run: starts one, follows its output, and picks it up after a reload. */
export function usePackageRuns(serverId: number, onFinished: () => void) {
    const base = `/servers/${serverId}/package-runs`;
    const latest = useHttp<Record<string, never>, PackageRun | null>({});
    const starter = useHttp<Record<string, never>, PackageRun>({});
    const events = useEventSource();
    const [run, setRun] = useState<PackageRun | null>(null);
    const [log, setLog] = useState('');
    const [open, setOpen] = useState(false);
    const offset = useRef(0);
    const retry = useRef<number | undefined>(undefined);
    const finished = useRef(onFinished);
    finished.current = onFinished;

    const follow = useCallback(
        (id: number, live: boolean) => {
            events.open(`${base}/${id}/stream?offset=${offset.current}`, {
                events: {
                    log: (event) => {
                        const data = JSON.parse(event.data) as { text: string; offset: number };
                        offset.current = data.offset;
                        setLog((current) => current + data.text);
                    },
                    done: (event) => {
                        const data = JSON.parse(event.data) as { ok: boolean; message: string | null };
                        events.close();
                        setRun((current) =>
                            current?.id === id
                                ? { ...current, status: data.ok ? 'succeeded' : 'failed', message: data.message }
                                : current,
                        );
                        if (live) finished.current();
                    },
                },
                // The panel ends a long stream, and may restart under an upgrade.
                onError: () => {
                    retry.current = window.setTimeout(() => follow(id, live), RECONNECT_MS);
                },
            });
        },
        [base, events],
    );

    const show = useCallback(
        (next: PackageRun) => {
            window.clearTimeout(retry.current);
            offset.current = 0;
            setLog('');
            setRun(next);
            follow(next.id, isActive(next));
        },
        [follow],
    );

    useEffect(() => {
        void latest.get(base, {
            onSuccess: (response) => {
                if (!response) return;
                show(response);
                if (isActive(response)) setOpen(true);
            },
        });
        return () => window.clearTimeout(retry.current);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [base]);

    const start = (
        operation: PackageOperation,
        packages: string[] = [],
        options: { onStarted?: () => void; onInvalid?: (message: string) => void } = {},
    ) => {
        starter.transform(() => ({ operation, packages }) as never);
        void starter.post(base, {
            onSuccess: (response) => {
                options.onStarted?.();
                show(response);
                setOpen(true);
            },
            onError: (errors: Record<string, unknown>) => {
                const [first] = Object.values(errors).flat();
                (options.onInvalid ?? toast.error)(typeof first === 'string' ? first : 'Nothing was changed.');
            },
            onHttpException: (response: { data: unknown }) => {
                toast.error(errorMessage(response.data) ?? 'Nothing was changed.');
            },
            onNetworkError: () => {
                toast.error('The panel did not answer.');
            },
        });
    };

    return { run, log, open, setOpen, start, starting: starter.processing };
}

export function PackageRunSheet({ runs }: { runs: ReturnType<typeof usePackageRuns> }) {
    const { run, log, open, setOpen } = runs;
    const note = run?.status === 'failed' ? run.message : isActive(run) ? 'Closing this panel does not stop it.' : null;

    return (
        <Sheet open={open && run !== null} onOpenChange={(next) => !next && setOpen(false)}>
            <SheetContent
                side="right"
                className="data-[side=right]:max-w-[calc(100vw-1.5rem)] sm:data-[side=right]:max-w-2xl"
            >
                {run && (
                    <>
                        <SheetHeader>
                            <SheetTitle className="pr-8">{OPERATION_LABEL[run.operation]}</SheetTitle>
                            <SheetDescription className="truncate" title={run.packages.join(', ') || undefined}>
                                {run.packages.join(', ') || 'Output from the server.'}
                            </SheetDescription>
                        </SheetHeader>
                        <div className="flex min-h-0 flex-1 flex-col gap-3 p-6">
                            <p
                                aria-live="polite"
                                className="flex shrink-0 flex-wrap items-center gap-x-2 text-xs/5 text-muted-foreground"
                            >
                                <DotLabel tone={RUN_STATUS[run.status].tone} className="font-medium text-foreground">
                                    {RUN_STATUS[run.status].label}
                                </DotLabel>
                                {note && <span className="min-w-0 break-words">{note}</span>}
                            </p>
                            <LogViewer
                                logs={log}
                                live={isActive(run)}
                                emptyText="Waiting for output…"
                                className="min-h-0 flex-1"
                            />
                        </div>
                    </>
                )}
            </SheetContent>
        </Sheet>
    );
}
