import { useHttp } from '@inertiajs/react';
import { X } from 'lucide-react';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useEventSource } from '../../../hooks/useEventSource';
import { formatDuration, formatWhen } from '../../../lib/deployment-format';
import { useOlderLog } from '../../../hooks/useOlderLog';
import { errorMessage } from '../../../lib/errorMessage';
import { toast } from '../../../lib/toast';
import { LogViewer } from '../../services/LogViewer';
import { Button } from '../../ui/button';
import { Sheet, SheetClose, SheetContent, SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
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
    exit_code: number | null;
    created_at: string;
    finished_at: string | null;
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
    const [logStart, setLogStart] = useState(0);
    const [open, setOpen] = useState(false);
    const offset = useRef(0);
    const retry = useRef<number | undefined>(undefined);
    const finished = useRef(onFinished);
    finished.current = onFinished;

    const follow = useCallback(
        (id: number, live: boolean) => {
            // With no offset the panel starts at the end of the log and says where that is.
            const from = offset.current > 0 ? `?offset=${offset.current}` : '';
            events.open(`${base}/${id}/stream${from}`, {
                events: {
                    log: (event) => {
                        const data = JSON.parse(event.data) as { text: string; offset: number; start?: number };
                        if (data.start !== undefined) setLogStart(data.start);
                        offset.current = data.offset;
                        setLog((current) => current + data.text);
                    },
                    done: (event) => {
                        const data = JSON.parse(event.data) as { ok: boolean; message: string | null };
                        events.close();
                        setRun((current) =>
                            current?.id === id
                                ? {
                                      ...current,
                                      status: data.ok ? 'succeeded' : 'failed',
                                      message: data.message,
                                      finished_at: current.finished_at ?? new Date().toISOString(),
                                  }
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
            setLogStart(0);
            setRun(next);
            follow(next.id, isActive(next));
        },
        [follow],
    );

    useEffect(() => {
        void latest.get(base, {
            onSuccess: (response) => {
                // The section offers its log; a panel nobody asked for would cover the page.
                if (response) show(response);
            },
        });
        return () => window.clearTimeout(retry.current);
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [base]);

    const start = (
        operation: PackageOperation,
        packages: string[] = [],
        options: {
            onStarted?: (run: PackageRun) => void;
            onInvalid?: (message: string) => void;
            /** Takes over from the toast for every way a start can be turned down. */
            onRefused?: (message: string) => void;
            /** Leaves the log closed; the caller shows the progress itself. */
            quiet?: boolean;
        } = {},
    ) => {
        starter.transform(() => ({ operation, packages }) as never);
        void starter.post(base, {
            onSuccess: (response) => {
                options.onStarted?.(response);
                show(response);
                if (!options.quiet) setOpen(true);
            },
            onError: (errors: Record<string, unknown>) => {
                const [first] = Object.values(errors).flat();
                (options.onRefused ?? options.onInvalid ?? toast.error)(
                    typeof first === 'string' ? first : 'Nothing was changed.',
                );
            },
            onHttpException: (response: { data: unknown }) => {
                (options.onRefused ?? toast.error)(errorMessage(response.data) ?? 'Nothing was changed.');
            },
            onNetworkError: () => {
                (options.onRefused ?? toast.error)('The panel did not answer.');
            },
        });
    };

    const openLog = (past: PackageRun, { quiet = false } = {}) => {
        if (past.id !== run?.id) show(past);
        if (!quiet) setOpen(true);
    };

    return { run, log, logStart, base, open, setOpen, openLog, start, starting: starter.processing };
}

/** What the header says under the title: how the run went, then the packages, which may be cut short. */
function describe(run: PackageRun, named: boolean): string {
    const parts: string[] = [];
    if (isActive(run)) parts.push('Keeps running if you close this');
    else if (run.finished_at) {
        parts.push(`Took ${formatDuration(run.created_at, run.finished_at)}`, formatWhen(run.finished_at));
    }
    if (run.status === 'failed' && run.exit_code !== null) parts.push(`Exit code ${run.exit_code}`);
    if (!named) parts.push(run.packages.join(', '));
    return parts.filter(Boolean).join(' · ') || 'Output from the server';
}

export function PackageRunSheet({ runs }: { runs: ReturnType<typeof usePackageRuns> }) {
    const { run, log, logStart, base, open, setOpen } = runs;
    const panel = useRef<HTMLDivElement>(null);

    return (
        <Sheet open={open && run !== null} onOpenChange={(next) => !next && setOpen(false)}>
            <SheetContent
                ref={panel}
                // Otherwise the first toolbar control takes focus and shows its ring.
                initialFocus={panel}
                side="right"
                showCloseButton={false}
                className="overflow-hidden bg-card outline-none data-[side=right]:h-[calc(100dvh-1.5rem)] data-[side=right]:w-[calc(100%-1.5rem)] sm:data-[side=right]:max-w-4xl"
            >
                {run && <PackageRunLog key={run.id} run={run} log={log} logStart={logStart} base={base} />}
            </SheetContent>
        </Sheet>
    );
}

function PackageRunLog({ run, log, logStart, base }: { run: PackageRun; log: string; logStart: number; base: string }) {
    const status = RUN_STATUS[run.status];
    const named = (run.operation === 'install' || run.operation === 'remove') && run.packages.length === 1;
    const title = named ? `${OPERATION_LABEL[run.operation]} ${run.packages[0]}` : OPERATION_LABEL[run.operation];
    const description = describe(run, named);

    return (
        <>
            <SheetHeader className="flex-row items-center gap-2.5 border-border/60 py-2.5 pr-3 pl-5">
                <div className="min-w-0 flex-1">
                    <div className="flex min-w-0 items-center gap-2.5">
                        <SheetTitle className="truncate text-sm leading-5" title={title}>
                            {title}
                        </SheetTitle>
                        <span aria-live="polite" className="flex shrink-0 text-xs text-muted-foreground">
                            <DotLabel tone={status.tone}>{status.label}</DotLabel>
                        </span>
                    </div>
                    <SheetDescription title={description} className="truncate text-xs leading-4 tabular-nums">
                        {description}
                    </SheetDescription>
                </div>
                <SheetClose render={<Button variant="ghost" size="icon-sm" aria-label="Close" title="Close (Esc)" />}>
                    <X />
                </SheetClose>
            </SheetHeader>
            {run.status === 'failed' && run.message && (
                <p
                    role="alert"
                    className="max-h-24 shrink-0 overflow-y-auto border-b border-border/60 px-5 py-2 text-xs/5 break-words text-destructive"
                >
                    {run.message}
                </p>
            )}
            <RunOutput run={run} log={log} logStart={logStart} base={base} />
        </>
    );
}

export function RunOutput({
    run,
    log,
    logStart,
    base,
}: {
    run: PackageRun;
    log: string;
    logStart: number;
    base: string;
}) {
    const { head, older } = useOlderLog(`${base}/${run.id}/log`, logStart);
    const live = isActive(run);

    return (
        <LogViewer
            logs={head + log}
            older={older}
            live={live}
            emptyText={live ? 'Waiting for output…' : 'This run left no output.'}
            className="min-h-0 flex-1"
        />
    );
}
