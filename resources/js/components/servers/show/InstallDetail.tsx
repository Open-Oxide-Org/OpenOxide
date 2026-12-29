import { ArrowLeft, Check, Download, Loader2, RotateCw } from 'lucide-react';
import { useEffect, useRef } from 'react';
import { LogViewer } from '../../services/LogViewer';
import { Button } from '../../ui/button';
import { SheetDescription, SheetHeader, SheetTitle } from '../../ui/sheet';
import { familyOf, PackageIcon } from './packageFamily';
import type { InstallState } from './packageInstall';
import { RunOutput, type usePackageRuns } from './PackageRunSheet';
import type { PackageCandidate } from './packageSearch';

/** One package's install, over the whole sheet: what to do with it at the top, its output below. */
export function InstallDetail({
    entry,
    state,
    runs,
    busy,
    error,
    onBack,
    onInstall,
    onDone,
}: {
    entry: PackageCandidate;
    state: InstallState;
    runs: ReturnType<typeof usePackageRuns>;
    busy: boolean;
    error?: string;
    onBack: () => void;
    onInstall: () => void;
    onDone: () => void;
}) {
    const { name } = entry;
    const { run } = runs;
    const failure = state.kind === 'failed' ? state.failure : null;
    const action = useRef<HTMLButtonElement>(null);
    const back = useRef<HTMLButtonElement>(null);
    // A run that is only history, from before this sheet opened, is not shown as this install's.
    const shown =
        state.kind !== 'idle' &&
        !runs.starting &&
        run?.operation === 'install' &&
        run.packages[0] === name &&
        (!failure || run.id === failure.run.id);

    useEffect(() => {
        (action.current && !action.current.disabled ? action.current : back.current)?.focus();
    }, [state.kind]);

    // Another install has taken the stream since this one failed; fetch its log again once that is over.
    useEffect(() => {
        if (failure && !busy && run?.id !== failure.run.id) runs.openLog(failure.run, { quiet: true });
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [failure, busy, run?.id]);

    return (
        <>
            <SheetHeader className="flex-row items-center gap-3 border-b border-border/60 py-3 pr-12 pl-3">
                <Button
                    ref={back}
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label="Back to packages"
                    title="Back to packages"
                    onClick={onBack}
                >
                    <ArrowLeft />
                </Button>
                <span className="flex size-8 shrink-0 items-center justify-center rounded-md bg-muted">
                    <PackageIcon family={familyOf(name)} className="size-4.5" />
                </span>
                <div className="min-w-0 flex-1">
                    <SheetTitle className="truncate font-mono text-sm" title={name}>
                        {name}
                    </SheetTitle>
                    <SheetDescription className="line-clamp-2 text-xs/5" title={entry.summary}>
                        {entry.summary || 'System package'}
                    </SheetDescription>
                </div>
                {state.kind === 'installing' ? (
                    <span role="status" className="flex shrink-0 items-center gap-1.5 text-xs font-medium">
                        <Loader2 aria-hidden className="size-3.5 animate-spin text-success" />
                        Installing…
                    </span>
                ) : state.kind === 'installed' ? (
                    <>
                        <span role="status" className="flex shrink-0 items-center gap-1.5 text-xs text-success">
                            <Check aria-hidden className="size-3.5" strokeWidth={2.5} />
                            Installed
                        </span>
                        <Button ref={action} type="button" size="sm" variant="outline" onClick={onDone}>
                            Done
                        </Button>
                    </>
                ) : (
                    <Button ref={action} type="button" size="sm" disabled={busy} onClick={onInstall}>
                        {failure ? <RotateCw /> : <Download />}
                        {failure ? 'Retry' : 'Install'}
                    </Button>
                )}
            </SheetHeader>
            {(failure || error) && (
                <p
                    role="alert"
                    className="max-h-24 shrink-0 overflow-y-auto border-b border-border/60 px-5 py-2 text-xs/5 break-words text-destructive"
                >
                    {failure?.reason ?? error}
                </p>
            )}
            {shown ? (
                <RunOutput key={run.id} run={run} log={runs.log} logStart={runs.logStart} base={runs.base} />
            ) : (
                <LogViewer
                    logs={failure?.tail.join('\n') ?? ''}
                    live={state.kind === 'installing'}
                    emptyText={
                        state.kind === 'installing'
                            ? 'Waiting for output…'
                            : state.kind === 'installed'
                              ? 'This package is already installed.'
                              : 'The output shows here once you install.'
                    }
                    className="min-h-0 flex-1"
                />
            )}
        </>
    );
}
